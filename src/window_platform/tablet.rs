//! Until winit's Wayland backend handles tablet-v2, pass pen input from
//! the editor's Wayland surface to egui's pointer input.

mod reader;

use eframe::egui::{self, Event, PointerButton, Pos2};
use reader::Reader;
use std::{io, thread};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::{ObjectId, WaylandError},
    delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat, wl_surface::WlSurface},
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_pad_group_v2::{self as pad_group, ZwpTabletPadGroupV2},
    zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2,
    zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2,
    zwp_tablet_pad_v2::{self as pad, ZwpTabletPadV2},
    zwp_tablet_seat_v2::{self as seat, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self as tool, ZwpTabletToolV2},
    zwp_tablet_v2::{self as tablet, ZwpTabletV2},
};

pub(crate) struct Tablet {
    // Drop the socket reader before the UI queue and the rest of its objects.
    reader: Reader,
    queue: EventQueue<TabletInput>,
    state: TabletInput,
    // Events can carry winit-owned proxies. Dispatch them on its thread.
    ui_thread: thread::ThreadId,
}

impl Tablet {
    pub(crate) fn from_window(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        // SAFETY: The editor stops the worker before winit closes the display.
        let (connection, surface) = unsafe { super::wayland::window_surface(cc) }?;
        let (globals, queue) = registry_queue_init::<TabletInput>(&connection).ok()?;
        let handle = queue.handle();
        // v1 has pen tips on both legacy and current compositors. V2 adds pad dials.
        let manager: ZwpTabletManagerV2 = globals.bind(&handle, 1..=1, ()).ok()?;
        let cursor = globals.bind(&handle, 1..=1, ()).ok();
        let reader = Reader::start(connection, cc.egui_ctx.clone()).ok()?;
        for global in globals.contents().clone_list() {
            if global.interface == WlSeat::interface().name {
                let seat: WlSeat = globals.registry().bind(global.name, 1, &handle, ());
                manager.get_tablet_seat(&seat, &handle, ());
            }
        }
        manager.destroy();
        flush(&queue).ok()?;

        Some(Self {
            reader,
            queue,
            state: TabletInput::new(surface, cursor),
            ui_thread: thread::current().id(),
        })
    }

    pub(crate) fn add_input(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if input.viewport_id != egui::ViewportId::ROOT {
            return;
        }

        let mut failed = self.reader.failed();
        if !failed && self.reader.pending() {
            assert_eq!(self.ui_thread, thread::current().id());
            failed = self.queue.dispatch_pending(&mut self.state).is_err()
                || flush(&self.queue).is_err()
                || self.reader.dispatched().is_err();
        }
        if failed {
            self.reader.stop();
            self.state.pen.clear(&mut self.state.events);
        }
        if self.state.events.is_empty() {
            return;
        }
        let zoom = ctx.zoom_factor();
        let modifiers = input
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::ModifiersChanged(modifiers) => Some(*modifiers),
                Event::WindowFocused(false) => Some(egui::Modifiers::NONE),
                _ => None,
            })
            .unwrap_or_else(|| ctx.input(|state| state.modifiers));
        for event in self.state.events.drain(..) {
            event.add_to(&mut input.events, zoom, modifiers);
        }
    }
}

fn flush(queue: &EventQueue<TabletInput>) -> Result<(), WaylandError> {
    match queue.flush() {
        Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        result => result,
    }
}

#[derive(Debug, PartialEq)]
enum PenEvent {
    Move(Pos2),
    Button {
        pos: Pos2,
        button: PointerButton,
        pressed: bool,
    },
    Cancel {
        pos: Pos2,
        button: PointerButton,
    },
    Gone,
}

/// Synthetic pointer position emitted on pen cancel so egui marks a pressed
/// stylus as dragged before releasing it without clicking buttons underneath.
pub(crate) const CANCEL_POS: Pos2 = egui::pos2(-1.0e6, -1.0e6);

impl PenEvent {
    fn add_to(self, events: &mut Vec<Event>, zoom: f32, modifiers: egui::Modifiers) {
        let to_points = |pos: Pos2| egui::pos2(pos.x / zoom, pos.y / zoom);
        let pointer_button = |pos, button, pressed| Event::PointerButton {
            pos: to_points(pos),
            button,
            pressed,
            modifiers,
        };
        match self {
            Self::Move(pos) => events.push(Event::PointerMoved(to_points(pos))),
            Self::Button {
                pos,
                button,
                pressed,
            } => {
                events.push(pointer_button(pos, button, pressed));
            }
            Self::Cancel { pos, button } => {
                // Mark the press as a drag before releasing at its last point.
                // A removed tool must not activate the button it was held over.
                events.push(Event::PointerMoved(CANCEL_POS));
                events.push(pointer_button(pos, button, false));
            }
            Self::Gone => events.push(Event::PointerGone),
        }
    }
}

const PEN_BUTTONS: [PointerButton; 3] = [
    PointerButton::Primary,
    PointerButton::Secondary,
    PointerButton::Middle,
];

fn barrel_button(code: u32) -> Option<PointerButton> {
    const BTN_RIGHT: u32 = 0x111;
    const BTN_MIDDLE: u32 = 0x112;
    const BTN_STYLUS: u32 = 0x14b;
    const BTN_STYLUS2: u32 = 0x14c;
    match code {
        BTN_STYLUS | BTN_RIGHT => Some(PointerButton::Secondary),
        BTN_STYLUS2 | BTN_MIDDLE => Some(PointerButton::Middle),
        _ => None,
    }
}

#[derive(Default)]
struct Pen {
    position: Option<Pos2>,
    moved: bool,
    down: [bool; PEN_BUTTONS.len()],
    before_motion: [bool; PEN_BUTTONS.len()],
    changes: Vec<(PointerButton, bool)>,
    leaving: bool,
}

impl Pen {
    fn motion(&mut self, pos: Pos2) {
        if self.position.is_none() {
            // Before the first known position, retain only buttons still held.
            // A completed tap has no position and cannot click at a later one.
            for button in PEN_BUTTONS {
                if std::mem::take(&mut self.before_motion[button as usize]) {
                    self.changes.push((button, true));
                }
            }
        }
        self.position = Some(pos);
        self.moved = true;
    }

    fn button(&mut self, button: PointerButton, pressed: bool) {
        if self.position.is_some() {
            self.changes.push((button, pressed));
        } else {
            self.before_motion[button as usize] = pressed;
        }
    }

    fn frame(&mut self, events: &mut Vec<PenEvent>) {
        if let Some(pos) = self.position {
            if std::mem::take(&mut self.moved) {
                events.push(PenEvent::Move(pos));
            }
            for (button, pressed) in self.changes.drain(..) {
                let down = &mut self.down[button as usize];
                if pressed != *down {
                    *down = pressed;
                    events.push(PenEvent::Button {
                        pos,
                        button,
                        pressed,
                    });
                }
            }
        }
        if self.leaving {
            self.clear(events);
        }
    }

    fn clear(&mut self, events: &mut Vec<PenEvent>) {
        if let Some(pos) = self.position {
            for button in PEN_BUTTONS {
                if self.down[button as usize] {
                    events.push(PenEvent::Cancel { pos, button });
                }
            }
            events.push(PenEvent::Gone);
        }
        *self = Self::default();
    }
}

struct TabletInput {
    surface: WlSurface,
    cursor: Option<WpCursorShapeManagerV1>,
    active: Option<ObjectId>,
    pen: Pen,
    events: Vec<PenEvent>,
}

impl TabletInput {
    fn new(surface: WlSurface, cursor: Option<WpCursorShapeManagerV1>) -> Self {
        Self {
            surface,
            cursor,
            active: None,
            pen: Pen::default(),
            events: Vec::new(),
        }
    }
}

impl Dispatch<ZwpTabletToolV2, ()> for TabletInput {
    fn event(
        state: &mut Self,
        proxy: &ZwpTabletToolV2,
        event: tool::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let id = proxy.id();
        if matches!(event, tool::Event::Removed) {
            if state.active.as_ref() == Some(&id) {
                state.pen.clear(&mut state.events);
                state.active = None;
            }
            proxy.destroy();
            return;
        }
        if let tool::Event::ProximityIn {
            ref surface,
            serial,
            ..
        } = event
        {
            if state.pen.leaving {
                state.pen.frame(&mut state.events);
                state.active = None;
            }
            if state.active.is_none() && *surface == state.surface {
                state.active = Some(id);
                if let Some(cursor) = &state.cursor {
                    let device = cursor.get_tablet_tool_v2(proxy, queue, ());
                    device.set_shape(serial, Shape::Default);
                    device.destroy();
                }
            }
            return;
        }
        if state.active.as_ref() != Some(&id) {
            return;
        }
        match event {
            tool::Event::ProximityOut => state.pen.leaving = true,
            tool::Event::Motion { x, y } if !state.pen.leaving => {
                state.pen.motion(egui::pos2(x as f32, y as f32));
            }
            tool::Event::Down { .. } if !state.pen.leaving => {
                state.pen.button(PointerButton::Primary, true);
            }
            tool::Event::Up if !state.pen.leaving => {
                state.pen.button(PointerButton::Primary, false);
            }
            tool::Event::Button {
                button,
                state: WEnum::Value(contact),
                ..
            } if !state.pen.leaving => {
                if let Some(button) = barrel_button(button) {
                    state
                        .pen
                        .button(button, contact == tool::ButtonState::Pressed);
                }
            }
            tool::Event::Frame { .. } => {
                if state.pen.leaving {
                    state.active = None;
                }
                state.pen.frame(&mut state.events);
            }
            _ => (),
        }
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for TabletInput {
    event_created_child!(TabletInput, ZwpTabletSeatV2, [
        seat::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        seat::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        seat::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);

    fn event(
        _: &mut Self,
        _: &ZwpTabletSeatV2,
        _: seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpTabletV2, ()> for TabletInput {
    fn event(
        _: &mut Self,
        proxy: &ZwpTabletV2,
        event: tablet::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, tablet::Event::Removed) {
            proxy.destroy();
        }
    }
}

// Pad actions are ignored. Accept their object announcements before
// destroying them, so tablets with buttons, rings or strips still bind safely.
impl Dispatch<ZwpTabletPadV2, ()> for TabletInput {
    event_created_child!(TabletInput, ZwpTabletPadV2, [
        pad::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);

    fn event(
        _: &mut Self,
        proxy: &ZwpTabletPadV2,
        event: pad::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, pad::Event::Done | pad::Event::Removed) {
            proxy.destroy();
        }
    }
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for TabletInput {
    event_created_child!(TabletInput, ZwpTabletPadGroupV2, [
        pad_group::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        pad_group::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);

    fn event(
        _: &mut Self,
        proxy: &ZwpTabletPadGroupV2,
        event: pad_group::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            pad_group::Event::Ring { ring } => ring.destroy(),
            pad_group::Event::Strip { strip } => strip.destroy(),
            pad_group::Event::Done => proxy.destroy(),
            _ => (),
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for TabletInput {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(TabletInput: ignore WpCursorShapeManagerV1);
delegate_noop!(TabletInput: ignore WpCursorShapeDeviceV1);
delegate_noop!(TabletInput: ignore WlSeat);
delegate_noop!(TabletInput: ignore ZwpTabletManagerV2);
delegate_noop!(TabletInput: ignore ZwpTabletPadRingV2);
delegate_noop!(TabletInput: ignore ZwpTabletPadStripV2);

#[cfg(test)]
mod tests {
    use super::*;
    use PointerButton::{Middle, Primary, Secondary};

    #[test]
    fn tip_click_reaches_egui_at_the_zoomed_position() {
        let mut input = egui::RawInput::default();
        let mut pen = Pen::default();
        pen.motion(egui::pos2(180.0, 90.0));
        pen.button(Primary, true);
        let mut events = Vec::new();
        pen.frame(&mut events);
        pen.button(Primary, false);
        pen.frame(&mut events);
        for event in events {
            event.add_to(&mut input.events, 1.5, egui::Modifiers::NONE);
        }

        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(input, |ui| {
            ui.input(|input| {
                assert!(input.pointer.primary_clicked());
                assert_eq!(input.pointer.interact_pos(), Some(egui::pos2(120.0, 60.0)));
            });
        });
        output.textures_delta.clear();
    }

    #[test]
    fn pen_drag_moves_while_down_and_releases_at_its_last_position() {
        let from = egui::pos2(40.0, 40.0);
        let to = egui::pos2(130.0, 40.0);
        let mut pen = Pen::default();
        pen.motion(from);
        pen.button(Primary, true);
        let mut events = Vec::new();
        pen.frame(&mut events);
        pen.motion(to);
        pen.frame(&mut events);
        pen.button(Primary, false);
        pen.leaving = true;
        pen.frame(&mut events);
        assert_eq!(
            events,
            [
                PenEvent::Move(from),
                PenEvent::Button {
                    pos: from,
                    button: Primary,
                    pressed: true
                },
                PenEvent::Move(to),
                PenEvent::Button {
                    pos: to,
                    button: Primary,
                    pressed: false
                },
                PenEvent::Gone,
            ],
        );
    }

    #[test]
    fn a_tap_in_one_tablet_frame_emits_both_tip_changes() {
        let pos = egui::pos2(120.0, 60.0);
        let mut pen = Pen::default();
        pen.motion(pos);
        pen.button(Primary, true);
        pen.button(Primary, false);
        let mut events = Vec::new();
        pen.frame(&mut events);
        assert_eq!(
            events,
            [
                PenEvent::Move(pos),
                PenEvent::Button {
                    pos,
                    button: Primary,
                    pressed: true
                },
                PenEvent::Button {
                    pos,
                    button: Primary,
                    pressed: false
                },
            ]
        );
    }

    #[test]
    fn a_tap_before_the_first_motion_does_not_click_at_the_next_position() {
        let mut pen = Pen::default();
        let mut events = Vec::new();
        pen.button(Primary, true);
        pen.button(Primary, false);
        pen.frame(&mut events);
        let pos = egui::pos2(120.0, 60.0);
        pen.motion(pos);
        pen.frame(&mut events);
        assert_eq!(events, [PenEvent::Move(pos)]);
    }

    #[test]
    fn buttons_held_before_first_motion_press_at_the_first_position() {
        let mut pen = Pen::default();
        pen.button(Primary, true);
        pen.button(Secondary, true);
        let mut events = Vec::new();
        pen.frame(&mut events);
        assert!(events.is_empty());
        let pos = egui::pos2(120.0, 60.0);
        pen.motion(pos);
        pen.frame(&mut events);
        assert_eq!(
            events,
            [
                PenEvent::Move(pos),
                PenEvent::Button {
                    pos,
                    button: Primary,
                    pressed: true
                },
                PenEvent::Button {
                    pos,
                    button: Secondary,
                    pressed: true
                },
            ],
        );
    }

    #[test]
    fn standard_barrel_button_codes_reach_egui_as_secondary_and_middle() {
        let pos = egui::pos2(120.0, 60.0);
        for (code, expected) in [
            (0x14b, Secondary),
            (0x111, Secondary),
            (0x14c, Middle),
            (0x112, Middle),
        ] {
            let mut input = egui::RawInput::default();
            let mut pen = Pen::default();
            pen.motion(pos);
            let button = barrel_button(code).expect("barrel button");
            pen.button(button, true);
            pen.button(button, false);
            let mut events = Vec::new();
            pen.frame(&mut events);
            for event in events {
                event.add_to(&mut input.events, 1.0, egui::Modifiers::NONE);
            }
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(input, |ui| {
                ui.input(|input| assert!(input.pointer.button_clicked(expected)));
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn removing_a_held_pen_does_not_click_or_leave_buttons_down() {
        let pos = egui::pos2(120.0, 60.0);
        let mut input = egui::RawInput::default();
        let mut pen = Pen::default();
        pen.motion(pos);
        for button in PEN_BUTTONS {
            pen.button(button, true);
        }
        let mut events = Vec::new();
        pen.frame(&mut events);
        pen.clear(&mut events);
        for event in events {
            event.add_to(&mut input.events, 1.0, egui::Modifiers::NONE);
        }

        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(input, |ui| {
            ui.input(|input| {
                for button in PEN_BUTTONS {
                    assert!(!input.pointer.button_clicked(button));
                    assert!(!input.pointer.button_down(button));
                }
                assert!(input.pointer.hover_pos().is_none());
                assert_eq!(input.pointer.interact_pos(), Some(pos));
            });
        });
        output.textures_delta.clear();
    }
}
