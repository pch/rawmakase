//! Until winit's Wayland backend handles tablet-v2, pass pen tip input from
//! the editor's Wayland surface to egui's pointer input.

use eframe::egui::{self, Event, PointerButton, Pos2};
use std::{
    io,
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::mpsc,
    thread::{self, JoinHandle},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::{ObjectId, WaylandError},
    delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat, wl_surface::WlSurface},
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
    events: mpsc::Receiver<PenEvent>,
    stop: UnixStream,
    worker: Option<JoinHandle<()>>,
}

impl Tablet {
    pub(crate) fn from_window(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        // SAFETY: The editor stops the worker before winit closes the display.
        let (connection, surface) = unsafe { super::wayland::window_surface(cc) }?;
        let (globals, queue) = registry_queue_init::<TabletInput>(&connection).ok()?;
        let handle = queue.handle();
        // v1 has pen tips on both legacy and current compositors. V2 adds pad dials.
        let manager: ZwpTabletManagerV2 = globals.bind(&handle, 1..=1, ()).ok()?;
        for global in globals.contents().clone_list() {
            if global.interface == WlSeat::interface().name {
                let seat: WlSeat = globals.registry().bind(global.name, 1, &handle, ());
                manager.get_tablet_seat(&seat, &handle, ());
            }
        }
        manager.destroy();

        let (stop, stopped) = UnixStream::pair().ok()?;
        let (send, events) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        let worker = thread::Builder::new()
            .name("Wayland tablet".into())
            .spawn(move || {
                let mut tablet = TabletInput::new(surface);
                let _ = dispatch(queue, &mut tablet, &stopped, &send, &ctx);
                // End a held button if the tablet queue fails while the app remains open.
                tablet.pen.clear(&mut tablet.events);
                tablet.wake(&send, &ctx);
            })
            .ok()?;
        Some(Self {
            events,
            stop,
            worker: Some(worker),
        })
    }

    pub(crate) fn add_input(&self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if input.viewport_id != egui::ViewportId::ROOT {
            return;
        }
        let Ok(first) = self.events.try_recv() else {
            return;
        };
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
        for event in std::iter::once(first).chain(self.events.try_iter()) {
            event.add_to(&mut input.events, zoom, modifiers);
        }
    }
}

impl Drop for Tablet {
    fn drop(&mut self) {
        // Wake the queue before joining it. It borrows winit's display, so it
        // must stop before we let the event loop drop that display.
        let _ = self.stop.shutdown(Shutdown::Both);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn dispatch(
    mut queue: EventQueue<TabletInput>,
    state: &mut TabletInput,
    stopped: &UnixStream,
    send: &mpsc::Sender<PenEvent>,
    ctx: &egui::Context,
) -> Result<(), Box<dyn std::error::Error>> {
    loop {
        queue.dispatch_pending(state)?;
        state.wake(send, ctx);
        let wants_write = match queue.flush() {
            Ok(()) => false,
            Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => true,
            Err(error) => return Err(error.into()),
        };
        // Prepare before polling so libwayland coordinates the socket read with
        // winit. If winit already filled our queue, check shutdown without
        // waiting on the display and then dispatch the queued events.
        let read = queue.prepare_read();
        let mut descriptors = [
            libc::pollfd {
                fd: stopped.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: read
                    .as_ref()
                    .map_or(-1, |read| read.connection_fd().as_raw_fd()),
                events: libc::POLLIN | if wants_write { libc::POLLOUT } else { 0 },
                revents: 0,
            },
        ];
        // SAFETY: Both descriptors stay open through the call and the array
        // holds exactly the number of entries provided to poll.
        let timeout = if read.is_some() { -1 } else { 0 };
        if unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as _, timeout) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        if descriptors[0].revents != 0 {
            return Ok(());
        }
        if let Some(read) = read
            && descriptors[1].revents & !libc::POLLOUT != 0
        {
            match read.read() {
                Ok(_) => (),
                Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => (),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum PenEvent {
    Move(Pos2),
    Tip { pos: Pos2, pressed: bool },
    Cancel(Pos2),
    Gone,
}

impl PenEvent {
    fn add_to(self, events: &mut Vec<Event>, zoom: f32, modifiers: egui::Modifiers) {
        let to_points = |pos: Pos2| egui::pos2(pos.x / zoom, pos.y / zoom);
        let tip = |pos, pressed| Event::PointerButton {
            pos: to_points(pos),
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        match self {
            Self::Move(pos) => events.push(Event::PointerMoved(to_points(pos))),
            Self::Tip { pos, pressed } => events.push(tip(pos, pressed)),
            Self::Cancel(pos) => {
                // Mark the press as a drag before releasing at its last point.
                // A removed tool must not activate the button it was held over.
                events.push(Event::PointerMoved(egui::pos2(-1.0e6, -1.0e6)));
                events.push(tip(pos, false));
            }
            Self::Gone => events.push(Event::PointerGone),
        }
    }
}

#[derive(Default)]
struct Pen {
    position: Option<Pos2>,
    moved: bool,
    down: bool,
    contacts: Vec<bool>,
    leaving: bool,
}

impl Pen {
    fn frame(&mut self, events: &mut Vec<PenEvent>) {
        if let Some(pos) = self.position {
            if std::mem::take(&mut self.moved) {
                events.push(PenEvent::Move(pos));
            }
            for pressed in self.contacts.drain(..) {
                if pressed != self.down {
                    self.down = pressed;
                    events.push(PenEvent::Tip { pos, pressed });
                }
            }
        }
        if self.leaving {
            self.clear(events);
        }
    }

    fn clear(&mut self, events: &mut Vec<PenEvent>) {
        if let Some(pos) = self.position {
            if self.down {
                events.push(PenEvent::Cancel(pos));
            }
            events.push(PenEvent::Gone);
        }
        *self = Self::default();
    }
}

struct TabletInput {
    surface: WlSurface,
    active: Option<ObjectId>,
    pen: Pen,
    events: Vec<PenEvent>,
}

impl TabletInput {
    fn new(surface: WlSurface) -> Self {
        Self {
            surface,
            active: None,
            pen: Pen::default(),
            events: Vec::new(),
        }
    }

    fn wake(&mut self, send: &mpsc::Sender<PenEvent>, ctx: &egui::Context) {
        if !self.events.is_empty() {
            for event in self.events.drain(..) {
                let _ = send.send(event);
            }
            ctx.request_repaint_of(egui::ViewportId::ROOT);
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
        _: &QueueHandle<Self>,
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
        if let tool::Event::ProximityIn { ref surface, .. } = event {
            if state.pen.leaving {
                state.pen.frame(&mut state.events);
                state.active = None;
            }
            if state.active.is_none() && *surface == state.surface {
                state.active = Some(id);
            }
            return;
        }
        if state.active.as_ref() != Some(&id) {
            return;
        }
        match event {
            tool::Event::ProximityOut => state.pen.leaving = true,
            tool::Event::Motion { x, y } if !state.pen.leaving => {
                state.pen.position = Some(egui::pos2(x as f32, y as f32));
                state.pen.moved = true;
            }
            tool::Event::Down { .. } if !state.pen.leaving => state.pen.contacts.push(true),
            tool::Event::Up if !state.pen.leaving => state.pen.contacts.push(false),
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

// Only the pen tip is used. Accept the pad's object announcements before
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

delegate_noop!(TabletInput: ignore WlSeat);
delegate_noop!(TabletInput: ignore ZwpTabletManagerV2);
delegate_noop!(TabletInput: ignore ZwpTabletPadRingV2);
delegate_noop!(TabletInput: ignore ZwpTabletPadStripV2);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_click_reaches_egui_at_the_zoomed_position() {
        let mut input = egui::RawInput::default();
        let mut pen = Pen {
            position: Some(egui::pos2(180.0, 90.0)),
            moved: true,
            contacts: vec![true],
            ..Pen::default()
        };
        let mut events = Vec::new();
        pen.frame(&mut events);
        pen.contacts.push(false);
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
        let mut pen = Pen {
            position: Some(from),
            moved: true,
            contacts: vec![true],
            ..Pen::default()
        };
        let mut events = Vec::new();
        pen.frame(&mut events);
        pen.position = Some(to);
        pen.moved = true;
        pen.frame(&mut events);
        pen.contacts.push(false);
        pen.leaving = true;
        pen.frame(&mut events);
        assert_eq!(
            events,
            [
                PenEvent::Move(from),
                PenEvent::Tip {
                    pos: from,
                    pressed: true
                },
                PenEvent::Move(to),
                PenEvent::Tip {
                    pos: to,
                    pressed: false
                },
                PenEvent::Gone,
            ],
        );
    }

    #[test]
    fn a_tap_in_one_tablet_frame_emits_both_tip_changes() {
        let pos = egui::pos2(120.0, 60.0);
        let mut pen = Pen {
            position: Some(pos),
            ..Pen::default()
        };
        let mut events = Vec::new();
        pen.contacts.extend([true, false]);
        pen.frame(&mut events);
        assert_eq!(
            events,
            [
                PenEvent::Tip { pos, pressed: true },
                PenEvent::Tip {
                    pos,
                    pressed: false
                },
            ]
        );
    }

    #[test]
    fn removing_a_held_pen_does_not_click_or_leave_the_button_down() {
        let pos = egui::pos2(120.0, 60.0);
        let mut input = egui::RawInput::default();
        let mut pen = Pen {
            position: Some(pos),
            contacts: vec![true],
            ..Pen::default()
        };
        let mut events = Vec::new();
        pen.frame(&mut events);
        pen.clear(&mut events);
        for event in events {
            event.add_to(&mut input.events, 1.0, egui::Modifiers::NONE);
        }

        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(input, |ui| {
            ui.input(|input| {
                assert!(!input.pointer.primary_clicked());
                assert!(!input.pointer.primary_down());
                assert!(input.pointer.hover_pos().is_none());
                assert_eq!(input.pointer.interact_pos(), Some(pos));
            });
        });
        output.textures_delta.clear();
    }
}
