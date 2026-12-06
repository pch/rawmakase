//! `egui` rendering and interaction adapter for [`Messages`].
//!
//! State lives in [`crate::app::shell::messages_state::Messages`] on
//! [`crate::app::core::AppCore`]. This module owns only transient UI geometry
//! (`MessagesUi`) and draws the top-bar line, running-work sweeps, floating
//! fallback when chrome is hidden, and the expanded message popover.
pub(in crate::app) use super::messages_state::{
    Entry, FADE, Level, Messages, TINT, Topic, Work, headline,
};
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::vertical_scroll;
use eframe::egui::{self, Color32, Rect, Stroke, Vec2};

/// The running line's share of its track, and its seconds per sweep.
const LIGHT_SHARE: f32 = 0.3;
const LIGHT_SWEEP: f64 = 1.1;
/// The running work's size in the bar, as an export's progress.
const WORK_SIZE: Vec2 = Vec2::new(190., 28.);

/// The bar's line at most, and what it leaves for the bar's own controls.
const LINE_WIDTH: f32 = 460.;
const BAR_RESERVE: f32 = 230.;
/// The whole messages' window: its width and its list's height at most.
const OPEN_WIDTH: f32 = 440.;
/// From the bar's line down to the bar's edge.
const BAR_BELOW_LINE: f32 = 9.;
const OPEN_HEIGHT: f32 = 360.;
/// The cross's box.
const CLOSE: f32 = 16.;

/// Transient `egui` layout and popover state for [`Messages`].
#[derive(Debug, Default)]
pub(in crate::app) struct MessagesUi {
    /// The whole messages are open, under the line.
    open: bool,
    /// The bar was drawn this frame.
    bar_drawn: bool,
    /// Where this frame's line is, if the bar drew it, and the open window's.
    line_rect: Option<Rect>,
    open_rect: Option<Rect>,
}

impl MessagesUi {
    /// Takes what is running, for this frame: what has run for a moment shows.
    /// Work that stopped forgets when it started.
    pub(in crate::app) fn set_work(
        &self,
        ctx: &egui::Context,
        messages: &mut Messages,
        work: Vec<Work>,
    ) {
        let now = ctx.input(|i| i.time);
        // Until each has had its moment, asked again every frame: a repaint can
        // land just short of it.
        if let Some(wait) = messages.set_work_at(now, work) {
            ctx.request_repaint_after(wait);
        }
    }

    /// Where the bar's message line was drawn this frame, if a message shows there.
    pub(in crate::app) fn line_rect(&self) -> Option<Rect> {
        self.line_rect
    }

    /// The top bar's left: running work, beside the other progress.
    pub(in crate::app) fn work_ui(&self, ui: &mut egui::Ui, messages: &Messages) {
        let palette = theme::palette(ui.ctx());
        let now = ui.input(|i| i.time);
        for work in messages.work() {
            work_ui(ui, work, now, &palette);
            ui.add_space(space::XL);
        }
    }

    /// The message that matters most, after the progress in the top bar: past a
    /// hairline when `after_progress`, so the two aren't taken for one.
    pub(in crate::app) fn line_ui(
        &mut self,
        ui: &mut egui::Ui,
        messages: &mut Messages,
        after_progress: bool,
    ) {
        self.bar_drawn = true;
        let palette = theme::palette(ui.ctx());
        let now = ui.input(|i| i.time);
        let others = messages.entries().len().saturating_sub(1);
        let Some(entry) = messages.shown_entry() else {
            self.line_rect = None;
            return;
        };
        if after_progress {
            ui.add_space(space::L);
            let (rule, _) = ui.allocate_exact_size(Vec2::new(1., 20.), egui::Sense::hover());
            ui.painter()
                .rect_filled(rule, 0., palette.tone(Tone::OUTLINE));
            ui.add_space(space::L);
        }
        let room = (ui.available_width() - BAR_RESERVE).clamp(120., LINE_WIDTH);
        let (rect, clicked, closed) = line_ui(ui, entry, others, room, now, &palette);
        self.line_rect = Some(rect);
        if clicked {
            self.open = !self.open;
        }
        if closed {
            messages.dismiss(|_| true);
        }
    }

    /// Shift+Esc dismisses every message, as the bar's cross does. Only taken when
    /// there is one, and before anything else reads Esc: some of it ignores modifiers, and
    /// a tool should not close with it. Free in Lightroom, unlike Cmd+.
    pub(in crate::app) fn dismiss_key(&self, ctx: &egui::Context, messages: &mut Messages) {
        if !messages.entries().is_empty()
            && crate::app::shell::frame_keys::FrameKeys::of(ctx)
                .take(&crate::app::shell::commands::registry::bindings::DISMISS_MESSAGES)
                .is_some()
        {
            messages.dismiss(|_| true);
        }
    }

    /// Ends the frame's messages: their time, the whole messages when open, and
    /// the bar's part in a corner of its own when no bar was drawn (the chrome
    /// hidden, so a problem still shows). Call once a frame, after the bar.
    pub(in crate::app) fn show(&mut self, ctx: &egui::Context, messages: &mut Messages) {
        let (now, focused, pointer) = ctx.input(|i| (i.time, i.focused, i.pointer.hover_pos()));
        let rects = [self.line_rect, self.open_rect];
        let over = pointer.is_some_and(|at| rects.iter().flatten().any(|r| r.contains(at)));
        messages.tick(now, over || self.open || !focused);
        if !self.bar_drawn {
            self.floating_ui(ctx, messages);
        }
        if messages.entries().is_empty() {
            self.open = false;
        }
        if self.open {
            self.open_ui(ctx, messages);
        } else {
            self.open_rect = None;
        }
        if let Some(wait) = messages.next_wake_delay(now) {
            ctx.request_repaint_after(wait);
        }
        self.line_rect = None;
        self.bar_drawn = false;
    }

    /// The bar's part where the bar is not: small, at the window's top.
    fn floating_ui(&mut self, ctx: &egui::Context, messages: &mut Messages) {
        if messages.work().is_empty() && messages.entries().is_empty() {
            return;
        }
        let palette = theme::palette(ctx);
        egui::Area::new(egui::Id::new("messages-no-bar"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0., space::M))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(palette.tone(Tone::BAR))
                    .corner_radius(radius::CARD)
                    .inner_margin(egui::Margin::symmetric(space::L as i8, space::XS as i8))
                    .show(ui, |ui| {
                        ui.set_max_width(LINE_WIDTH + BAR_RESERVE);
                        ui.horizontal(|ui| {
                            self.work_ui(ui, messages);
                            let after_progress = !messages.work().is_empty();
                            self.line_ui(ui, messages, after_progress);
                        });
                    });
            });
    }

    /// Every message in full, under the line, until clicked away.
    fn open_ui(&mut self, ctx: &egui::Context, messages: &mut Messages) {
        let palette = theme::palette(ctx);
        // Its lamp and words under the line's, its top clear of the bar.
        let at = self.line_rect.map_or(egui::pos2(space::XL, 48.), |r| {
            r.left_bottom() + Vec2::new(-(space::L + 1.), BAR_BELOW_LINE + space::XS)
        });
        let mut dismissed = None;
        let mut all = false;
        let area = egui::Area::new(egui::Id::new("messages-open"))
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .constrain(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(palette.tone(Tone::CARD))
                    .stroke(Stroke::new(1., palette.tone(Tone::OUTLINE)))
                    .corner_radius(radius::CARD)
                    .inner_margin(space::L as i8)
                    .show(ui, |ui| {
                        ui.set_width(OPEN_WIDTH);
                        // Its own state per list, none from a longer or shorter one.
                        let listed: Vec<u64> = messages.entries().iter().map(|c| c.id).collect();
                        vertical_scroll()
                            .id_salt(("messages-open", listed))
                            .max_height(OPEN_HEIGHT)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (i, entry) in messages.entries().iter().enumerate() {
                                    if i > 0 {
                                        ui.add_space(space::L);
                                    }
                                    if message_ui(ui, entry, &palette) {
                                        dismissed = Some(entry.id);
                                    }
                                }
                            });
                        if messages.entries().len() > 1 {
                            ui.add_space(space::M);
                            // At the far end, under the crosses.
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                all = link_ui(
                                    ui,
                                    "Dismiss all",
                                    egui::Id::new("messages-all"),
                                    &palette,
                                );
                            });
                        }
                    });
            });
        let rect = area.response.rect;
        // An idle window draws only what is asked for: until its size settles.
        if self.open_rect != Some(rect) {
            ctx.request_repaint();
        }
        self.open_rect = Some(rect);
        let away = ctx.input(|i| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|at| {
                    !rect.contains(at) && !self.line_rect.is_some_and(|r| r.contains(at))
                })
        });
        if away {
            self.open = false;
        }
        if all {
            messages.dismiss(|_| true);
        } else if let Some(id) = dismissed {
            messages.dismiss(|c| c.id == id);
        }
    }
}

/// The id of a message's dismiss cross in the bar.
fn close_id(id: u64) -> egui::Id {
    egui::Id::new("message-close").with(id)
}
/// The id of the bar's line, which opens the messages.
fn line_id(id: u64) -> egui::Id {
    egui::Id::new("message-line").with(id)
}

fn lamp_colour(level: Level, palette: &theme::Palette) -> Color32 {
    match level {
        Level::Failure => palette.danger(),
        Level::Warning => palette.warning(),
        Level::Note | Level::Done => palette.tone(Tone::SECONDARY),
    }
}

/// The running line's stretch of `track` at time `now`, swept back and forth.
/// Goes by the clock, not by frames.
fn running_light(track: Rect, now: f64) -> Rect {
    let phase = (now / LIGHT_SWEEP * std::f64::consts::PI).sin() as f32;
    let width = track.width() * LIGHT_SHARE;
    let left = track.left() + (phase * 0.5 + 0.5) * (track.width() - width);
    Rect::from_min_size(
        egui::pos2(left, track.top()),
        Vec2::new(width, track.height()),
    )
}

/// Running work as an export's progress is drawn: its label over a line, here
/// one that sweeps, as how far it has come isn't known.
fn work_ui(ui: &mut egui::Ui, work: &Work, now: f64, palette: &theme::Palette) {
    let (rect, _) = ui.allocate_exact_size(WORK_SIZE, egui::Sense::hover());
    let label = work.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let galley = ui.painter().layout(
        label,
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::SOFT),
        rect.width(),
    );
    // One line: the top row, whatever the text holds.
    let clip = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 14.));
    ui.painter()
        .with_clip_rect(clip)
        .galley(rect.min, galley, palette.tone(Tone::SOFT));
    let track = Rect::from_min_size(
        egui::pos2(rect.left(), rect.top() + 17.),
        Vec2::new(rect.width(), 4.),
    );
    ui.painter()
        .rect_filled(track, radius::SMALL, palette.tone(Tone::OUTLINE));
    ui.painter().rect_filled(
        running_light(track, now),
        radius::SMALL,
        Color32::from_rgb(110, 150, 190),
    );
    ui.ctx().request_repaint();
}

/// The bar's line: its lamp and words, how many more there are, and the cross.
/// Returns its rectangle, and whether it was clicked and whether it was closed.
fn line_ui(
    ui: &mut egui::Ui,
    entry: &Entry,
    others: usize,
    width: f32,
    now: f64,
    palette: &theme::Palette,
) -> (Rect, bool, bool) {
    let flat = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let font = egui::FontId::proportional(text::SMALL);
    let more = (others > 0).then(|| format!("+{others}"));
    let extra = more.as_ref().map_or(0., |m| {
        ui.painter()
            .layout_no_wrap(m.clone(), font.clone(), Color32::WHITE)
            .size()
            .x
            + space::S
    });
    let lamp = 12.;
    let words_room = width - lamp - extra - CLOSE - space::S;
    let mut job =
        egui::text::LayoutJob::simple_singleline(flat, font.clone(), palette.tone(Tone::TEXT));
    job.wrap = egui::text::TextWrapping::truncate_at_width(words_room);
    let galley = ui.painter().layout_job(job);
    let used = lamp + galley.size().x + extra + space::S + CLOSE;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(used, 26.), egui::Sense::hover());
    let colour = lamp_colour(entry.level, palette);
    // Tints once as it arrives, then rests.
    if let Some(shown) = entry.shown.filter(|_| entry.level >= Level::Warning) {
        let fade = 1. - (now - shown) / TINT;
        if fade > 0. {
            ui.painter().rect_filled(
                rect.expand2(Vec2::new(space::S, 0.)),
                radius::CONTROL,
                colour.gamma_multiply(0.2 * fade as f32),
            );
        }
    }
    let opacity = entry
        .left
        .map_or(1., |left| ((left / FADE) as f32).clamp(0., 1.));
    let painter = ui.painter().clone();
    let painter = {
        let mut p = painter;
        p.set_opacity(opacity);
        p
    };
    painter.circle_filled(egui::pos2(rect.left() + 3., rect.center().y), 3., colour);
    let y = rect.center().y - galley.size().y / 2.;
    let words_at = egui::pos2(rect.left() + lamp, y);
    let words_width = galley.size().x;
    painter.galley(words_at, galley, palette.tone(Tone::TEXT));
    let mut x = rect.left() + lamp + words_width + space::S;
    if let Some(more) = more {
        let m = painter.layout_no_wrap(more, font, palette.tone(Tone::MUTED));
        let w = m.size().x;
        painter.galley(
            egui::pos2(x, rect.center().y - m.size().y / 2.),
            m,
            palette.tone(Tone::MUTED),
        );
        x += w + space::S;
    }
    let words = Rect::from_min_max(rect.min, egui::pos2(x, rect.max.y));
    let opens = ui
        .interact(words, line_id(entry.id), egui::Sense::CLICK)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Show the whole message · Shift+Esc dismisses");
    let cross = Rect::from_center_size(
        egui::pos2(x + CLOSE / 2., rect.center().y),
        Vec2::splat(CLOSE),
    );
    // The cross only with the pointer on the line: at rest, no second cross
    // beside the progress's Stop.
    let on_line = ui.rect_contains_pointer(rect);
    let closes = cross_ui(
        ui,
        cross,
        close_id(entry.id),
        on_line,
        if others > 0 {
            "Dismiss all · Shift+Esc"
        } else {
            "Dismiss · Shift+Esc"
        },
        palette,
    );
    (rect, opens.clicked(), closes)
}

/// One message in full; whether its cross was clicked.
fn message_ui(ui: &mut egui::Ui, entry: &Entry, palette: &theme::Palette) -> bool {
    let (head, rest) = headline(&entry.text);
    let words = |text: &str, tone| {
        egui::Label::new(
            egui::RichText::new(text)
                .size(text::LABEL)
                .color(palette.tone(tone)),
        )
        .wrap()
        .selectable(false)
    };
    let mut closed = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        let (lamp, _) = ui.allocate_exact_size(Vec2::new(12., 16.), egui::Sense::hover());
        ui.painter().circle_filled(
            egui::pos2(lamp.left() + 3., lamp.center().y),
            3.,
            lamp_colour(entry.level, palette),
        );
        ui.allocate_ui_with_layout(
            Vec2::new((ui.available_width() - CLOSE - space::S).max(40.), 0.),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                // All its width, short words or not: the cross stays at the far end.
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = space::XXS;
                ui.add(words(head, Tone::TEXT));
                if let Some(rest) = rest {
                    ui.add(words(rest, Tone::SECONDARY));
                }
                if let Some(detail) = &entry.detail {
                    ui.add(words(detail, Tone::SECONDARY));
                }
                if entry.level == Level::Failure
                    && link_ui(ui, "Copy", egui::Id::new((entry.id, "copy")), palette)
                {
                    ui.ctx().copy_text(entry.text.clone());
                }
            },
        );
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(CLOSE), egui::Sense::hover());
        closed = cross_ui(
            ui,
            rect,
            close_id(entry.id).with("open"),
            true,
            "Dismiss",
            palette,
        );
    });
    closed
}

/// A quiet word that acts when clicked. Pointer only.
fn link_ui(ui: &mut egui::Ui, label: &str, id: egui::Id, palette: &theme::Palette) -> bool {
    let galley = ui.painter().layout_no_wrap(
        label.into(),
        egui::FontId::proportional(text::SMALL),
        Color32::PLACEHOLDER,
    );
    let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
    let response = ui.interact(rect, id, egui::Sense::CLICK);
    let tone = if response.hovered() {
        Tone::STRONG
    } else {
        Tone::MUTED
    };
    ui.painter().galley(rect.min, galley, palette.tone(tone));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The dismiss cross, as the bar's others are drawn. Pointer only.
fn cross_ui(
    ui: &mut egui::Ui,
    rect: Rect,
    id: egui::Id,
    visible: bool,
    hint: &str,
    palette: &theme::Palette,
) -> bool {
    let response = ui
        .interact(rect, id, egui::Sense::CLICK)
        .on_hover_text(hint);
    let tone = if response.hovered() {
        Tone::STRONG
    } else {
        Tone::SECONDARY
    };
    if !visible {
        return response.clicked();
    }
    crate::app::ui::icons::paint_at(
        ui.painter(),
        crate::app::ui::icons::Icon::Close,
        rect.center(),
        13.,
        palette.tone(tone),
    );
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHY: &str = "No camera look fitted: The preview does not line up with the photo (detail correlation 0.40)";

    fn frame(
        ctx: &egui::Context,
        ui_state: &mut MessagesUi,
        m: &mut Messages,
        time: f64,
        events: Vec<egui::Event>,
    ) {
        let input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1200., 800.),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.horizontal(|ui| {
                ui_state.dismiss_key(ui.ctx(), m);
                ui_state.work_ui(ui, m);
                let after = !m.work().is_empty();
                ui_state.line_ui(ui, m, after);
            });
            ui_state.show(ui.ctx(), m);
        });
        output.textures_delta.clear();
    }
    fn click(at: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(at), button(true), button(false)]
    }
    fn click_id(
        ctx: &egui::Context,
        ui_state: &mut MessagesUi,
        m: &mut Messages,
        id: egui::Id,
        time: f64,
    ) {
        let at = ctx.read_response(id).expect("drawn").rect.center();
        frame(ctx, ui_state, m, time, vec![egui::Event::PointerMoved(at)]);
        frame(ctx, ui_state, m, time + 0.05, click(at));
        frame(ctx, ui_state, m, time + 0.1, vec![]);
    }

    #[test]
    fn a_failure_stays_until_dismissed_and_later_progress_does_not_hide_it() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.fail(WHY);
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        m.note("Reading RAW…");
        assert_eq!(m.quiet_line(), "Reading RAW…");
        frame(&ctx, &mut ui_state, &mut m, 3600., vec![]);
        frame(&ctx, &mut ui_state, &mut m, 7200., vec![]);
        assert!(m.has_entry(WHY), "a failure does not expire");
        let id = m.entries()[0].id;
        click_id(&ctx, &mut ui_state, &mut m, close_id(id), 7201.);
        assert!(m.entries().is_empty(), "the cross takes it away");
    }

    #[test]
    fn a_dismissed_save_failure_stays_away_through_retries_until_settled() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        let failed = "Edits not saved: disk full";
        m.fail_on(Topic::Save, failed);
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        frame(&ctx, &mut ui_state, &mut m, 0.1, vec![]);
        let id = m.entries()[0].id;
        click_id(&ctx, &mut ui_state, &mut m, close_id(id), 0.2);
        assert!(m.entries().is_empty());
        m.fail_on(Topic::Save, failed);
        assert!(m.entries().is_empty(), "the retry failed the same way");
        m.fail_on(Topic::Save, "Edits not saved: catalog locked");
        assert_eq!(m.entries().len(), 1, "a different failure is news");
        m.settle(Topic::Save);
        m.fail_on(Topic::Save, failed);
        assert_eq!(
            m.entries().len(),
            1,
            "failing again after a save is news too"
        );
    }

    #[test]
    fn a_long_message_stays_one_line_until_opened_and_then_is_bounded() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.fail(format!(
            "Export stopped: {}",
            "very\nlong reason ".repeat(400)
        ));
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        frame(&ctx, &mut ui_state, &mut m, 0.1, vec![]);
        let id = m.entries()[0].id;
        let line = ctx.read_response(line_id(id)).expect("drawn").rect;
        assert!(
            line.height() <= 26. && line.width() <= LINE_WIDTH,
            "{line:?}"
        );
        click_id(&ctx, &mut ui_state, &mut m, line_id(id), 0.2);
        assert!(ui_state.open);
        let open = ctx
            .memory(|mem| mem.area_rect(egui::Id::new("messages-open")))
            .unwrap();
        assert!(open.height() <= OPEN_HEIGHT + 60., "{open:?}");
        assert!(open.width() <= OPEN_WIDTH + 40., "{open:?}");
        // A click elsewhere puts it away; the message stays.
        frame(
            &ctx,
            &mut ui_state,
            &mut m,
            0.5,
            click(egui::pos2(1100., 700.)),
        );
        assert!(!ui_state.open);
        assert_eq!(m.entries().len(), 1);
    }

    #[test]
    fn the_bars_cross_dismisses_every_message() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.warn("A warning");
        m.fail("A failure");
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        frame(&ctx, &mut ui_state, &mut m, 0.1, vec![]);
        let id = m.shown_entry().unwrap().id;
        click_id(&ctx, &mut ui_state, &mut m, close_id(id), 0.2);
        assert!(m.entries().is_empty());
    }

    #[test]
    fn without_a_bar_a_failure_still_shows() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.fail(WHY);
        for time in [0., 0.1] {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| ui_state.show(ui.ctx(), &mut m));
            output.textures_delta.clear();
        }
        assert!(ctx.read_response(close_id(m.entries()[0].id)).is_some());
    }

    #[test]
    fn an_open_messages_cross_is_at_the_far_end_however_short_its_words() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.warn("Short");
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        frame(&ctx, &mut ui_state, &mut m, 0.1, vec![]);
        let id = m.entries()[0].id;
        click_id(&ctx, &mut ui_state, &mut m, line_id(id), 0.2);
        frame(&ctx, &mut ui_state, &mut m, 0.5, vec![]);
        let open = ctx
            .memory(|mem| mem.area_rect(egui::Id::new("messages-open")))
            .unwrap();
        let cross = ctx
            .read_response(close_id(id).with("open"))
            .expect("drawn")
            .rect;
        assert!(
            open.right() - cross.right() <= 2. * space::L,
            "{cross:?} in {open:?}"
        );
    }

    /// Reopened for a longer message, it shows it all from the first frame.
    #[test]
    fn a_message_opened_after_a_shorter_one_shows_whole_at_once() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.warn("Short");
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        ui_state.open = true;
        frame(&ctx, &mut ui_state, &mut m, 0.1, vec![]);
        frame(&ctx, &mut ui_state, &mut m, 0.2, vec![]);
        ui_state.open = false;
        m.dismiss(|_| true);
        frame(&ctx, &mut ui_state, &mut m, 0.3, vec![]);
        m.warn_with_detail("Exported", "one\ntwo\nthree\nfour\nfive\nsix".to_string());
        ui_state.open = true;
        frame(&ctx, &mut ui_state, &mut m, 0.4, vec![]);
        let height = || {
            ctx.memory(|mem| mem.area_rect(egui::Id::new("messages-open")))
                .unwrap()
                .height()
        };
        let first = height();
        frame(&ctx, &mut ui_state, &mut m, 0.5, vec![]);
        frame(&ctx, &mut ui_state, &mut m, 0.6, vec![]);
        assert_eq!(first, height(), "the first frame already shows it all");
    }

    #[test]
    fn dismiss_all_ends_at_the_panels_far_end() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.warn("One");
        m.fail("Two");
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        ui_state.open = true;
        frame(&ctx, &mut ui_state, &mut m, 0.1, vec![]);
        frame(&ctx, &mut ui_state, &mut m, 0.2, vec![]);
        let open = ui_state.open_rect.unwrap();
        let all = ctx
            .read_response(egui::Id::new("messages-all"))
            .expect("drawn")
            .rect;
        assert!(
            open.right() - all.right() <= 2. * space::L,
            "{all:?} in {open:?}"
        );
        // And it does what it says.
        click_id(
            &ctx,
            &mut ui_state,
            &mut m,
            egui::Id::new("messages-all"),
            0.3,
        );
        assert!(m.entries().is_empty());
    }

    #[test]
    fn the_bar_part_never_takes_the_keyboard() {
        let ctx = egui::Context::default();
        let mut ui_state = MessagesUi::default();
        let mut m = Messages::default();
        m.fail(WHY);
        frame(&ctx, &mut ui_state, &mut m, 0., vec![]);
        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for time in [0.1, 0.2, 0.3] {
            frame(
                &ctx,
                &mut ui_state,
                &mut m,
                time,
                vec![key(egui::Key::Tab, true), key(egui::Key::Tab, false)],
            );
            assert_eq!(ctx.memory(|mem| mem.focused()), None);
        }
        frame(
            &ctx,
            &mut ui_state,
            &mut m,
            0.4,
            vec![key(egui::Key::Enter, true), key(egui::Key::Enter, false)],
        );
        assert_eq!(m.entries().len(), 1);
    }

    fn working(text: &str) -> Vec<Work> {
        vec![Work {
            key: "fit",
            text: text.into(),
        }]
    }

    #[test]
    fn work_shows_after_a_moment_and_goes_with_the_work() {
        let ctx = egui::Context::default();
        let ui_state = MessagesUi::default();
        let mut m = Messages::default();
        ui_state.set_work(&ctx, &mut m, working("Long"));
        assert!(m.work().is_empty(), "a moment first");
        let later = egui::RawInput {
            time: Some(1.),
            ..Default::default()
        };
        let mut output = ctx.run_ui(later, |ui| {
            ui_state.set_work(ui.ctx(), &mut m, working("Long"))
        });
        output.textures_delta.clear();
        assert_eq!(m.work().len(), 1);
        let gone = egui::RawInput {
            time: Some(2.),
            ..Default::default()
        };
        let mut output = ctx.run_ui(gone, |ui| ui_state.set_work(ui.ctx(), &mut m, vec![]));
        output.textures_delta.clear();
        assert!(m.work().is_empty() && m.working_empty());
    }

    /// egui takes its predicted frame time off a repaint's delay, so one wake
    /// can land just short of the moment: it must ask again.
    #[test]
    fn work_waiting_its_moment_keeps_asking_for_a_repaint() {
        let ctx = egui::Context::default();
        let ui_state = MessagesUi::default();
        let mut m = Messages::default();
        // Past the frames egui repaints by itself at the start.
        for time in [0., 0.05, 0.1, 0.15, 0.2, 0.25, 0.3, 0.333] {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui_state.set_work(ui.ctx(), &mut m, working("Long"))
            });
            output.textures_delta.clear();
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert!(
                delay <= std::time::Duration::from_secs(1),
                "{delay:?} at {time}"
            );
        }
    }

    #[test]
    fn the_running_line_moves_and_stays_on_its_track() {
        let track = Rect::from_min_size(egui::pos2(100., 40.), Vec2::new(190., 4.));
        assert_ne!(
            running_light(track, 0.).left(),
            running_light(track, 0.3).left()
        );
        for i in 0..200 {
            let light = running_light(track, f64::from(i) * 0.05);
            assert!(track.expand(0.01).contains_rect(light), "{light:?}");
        }
    }

    #[test]
    fn work_with_a_place_of_its_own_is_not_said_again() {
        let ctx = egui::Context::default();
        let e = crate::app::Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let keys: Vec<_> = e.running_work().iter().map(|w| w.key).collect();
        assert!(keys.is_empty(), "{keys:?}");
    }

    #[test]
    fn a_task_shows_as_running_until_it_ends_whichever_way() {
        let ctx = egui::Context::default();
        let mut e = crate::app::Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let shows = |e: &crate::app::Editor| e.running_work().iter().any(|w| w.key == "auto");
        assert!(!shows(&e));
        // Finished, as success and failure both report.
        let (generation, _) = e.core.document.auto.start();
        assert!(shows(&e));
        e.core.document.auto.finish(generation);
        assert!(!shows(&e));
        // Cancelled.
        e.core.document.auto.start();
        e.core.document.auto.invalidate();
        assert!(!shows(&e));
        // A panic in the worker: `failed` reports it, and the event ends the task.
        e.core.document.auto.start();
        let id = e.core.document.load_id();
        crate::app::task::spawn(
            e.core.tx.clone(),
            e.core.wake.clone(),
            |_| panic!("the worker"),
            move |tx, message| {
                let _ = tx.send(crate::app::worker::Event::Auto {
                    id,
                    kind: crate::app::worker::AutoKind::Settings,
                    result: Err(message),
                    holder_in_crop: false,
                });
            },
        );
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while shows(&e) && std::time::Instant::now() < until {
            e.events(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!shows(&e), "the panic ended it");
        assert!(
            e.core.messages.line().contains("the worker"),
            "{}",
            e.core.messages.line()
        );
        // The photo going takes it along.
        e.core.document.auto.start();
        e.core.document.reset(None);
        assert!(!shows(&e));
    }
}

#[cfg(test)]
#[path = "messages_editor_tests.rs"]
mod editor_tests;
