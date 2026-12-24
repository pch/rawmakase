//! The zoom of the photo views, shared by Develop and the Library's Loupe, and
//! the slider that sets it, in place of Lightroom's Navigator (its minimap is
//! `minimap`'s). One `Zoom` is the view's zoom wherever the photo is shown, so
//! Develop, the Loupe and its JPEG/TIFF/PNG view all keep the same level and
//! place.
use crate::app::image_buffer::Rect2;
use crate::app::ui::design::{Tone, radius, text};
use crate::app::ui::theme;
use crate::app::view::zoom::MIN_LEVEL;
pub(in crate::app) use crate::app::view::zoom::{
    Glide, PRESETS, Zoom, ZoomChoice, max_level, min_level, stepped,
};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// Converts an [`egui::Rect`] into a plain [`Rect2`].
pub(in crate::app) fn rect_to_plain(rect: Rect) -> Rect2 {
    Rect2::from_min_max([rect.min.x, rect.min.y], [rect.max.x, rect.max.y])
}

/// Converts a plain [`Rect2`] back into an [`egui::Rect`].
pub(in crate::app) fn rect_from_plain(rect: Rect2) -> Rect {
    Rect::from_min_max(
        Pos2::new(rect.min[0], rect.min[1]),
        Pos2::new(rect.max[0], rect.max[1]),
    )
}

/// How far this frame's two-finger trackpad scroll, or mouse wheel, pans the
/// zoomed-in photo in the view of `response`, in points, as a hand drag would.
/// Every view that zooms a photo pans by it. It is zero while the pointer is
/// off the view or a button is held.
///
/// `under_lens` says that the pointer is under a magnifier lens that follows
/// it. The vertical scroll, and the horizontal scroll with Shift, then step
/// the lens's level
/// ([`Magnifier::read_wheel`](super::magnifier::Magnifier::read_wheel)), and
/// only a plain horizontal scroll pans.
pub(in crate::app) fn scroll_pan(
    ui: &egui::Ui,
    response: &egui::Response,
    under_lens: bool,
) -> Vec2 {
    if !response.hovered() {
        return Vec2::ZERO;
    }
    let line = ui.ctx().options(|o| o.input_options.line_scroll_speed);
    ui.input(|i| {
        let scroll = i.smooth_scroll_delta;
        if i.pointer.any_down() {
            Vec2::ZERO
        } else if !under_lens {
            scroll
        } else if scroll.x == 0. {
            Vec2::ZERO
        } else {
            // egui turns a scroll begun with Shift sideways to its end, though
            // Shift is let go: what the wheel itself sent says which it is.
            let sideways = i.events.iter().filter_map(|event| match event {
                egui::Event::MouseWheel {
                    unit,
                    delta,
                    phase: egui::TouchPhase::Move,
                    modifiers,
                } if !modifiers.shift && !modifiers.command => Some(match unit {
                    egui::MouseWheelUnit::Point => delta.x,
                    egui::MouseWheelUnit::Line => delta.x * line,
                    egui::MouseWheelUnit::Page => delta.x * response.rect.width(),
                }),
                _ => None,
            });
            Vec2::new(sideways.sum(), 0.)
        }
    })
}

/// A photo's texture as the minimap draws it.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct Photo {
    pub(in crate::app) texture: egui::TextureId,
    /// Its size as shown.
    pub(in crate::app) size: Vec2,
    /// The quarter turns clockwise it is drawn with: a render from before a
    /// turn, until one after it lands.
    pub(in crate::app) turns: u8,
}
impl Photo {
    /// A texture of `size` drawn `turns` quarter turns clockwise, at its
    /// turned size.
    pub(in crate::app) fn turned(texture: egui::TextureId, size: Vec2, turns: u8) -> Self {
        let size = if turns % 2 == 1 { size.yx() } else { size };
        Self {
            texture,
            size,
            turns,
        }
    }
}

/// The zoom slider, in a toolbar button's shape `height` high: `−`, a track from
/// `min_level(fit)` (6.25% for most photos) to 1600% on a log scale with ticks
/// at Fit and 100%, `+`, and the level shown, which opens a menu of Fit and
/// [`PRESETS`]. `zoom` is on a photo that fits at `fit` screen pixels per image
/// pixel (a nominal level until the photo's size is known).
pub(in crate::app) fn zoom_slider(
    ui: &mut egui::Ui,
    zoom: Zoom,
    fit: Option<f32>,
    width: f32,
    height: f32,
) -> Option<ZoomChoice> {
    const BUTTON: f32 = 20.;
    const LABEL: f32 = 52.;
    let palette = theme::palette(ui.ctx());
    let fit = fit.filter(|f| f.is_finite() && *f > 0.).unwrap_or(0.1);
    let min = min_level(fit);
    let max = max_level(fit);
    let current = if zoom.on { zoom.level } else { fit };
    let span = (max / min).ln();
    let to_t = |level: f32| ((level / min).ln() / span).clamp(0., 1.);
    let from_t = |t: f32| min * (span * t).exp();
    let (outer, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter()
        .rect_filled(outer, radius::CONTROL, palette.tone(Tone::CARD));
    // − track + level, packed: the level reads as part of the control.
    let rect = outer.shrink2(Vec2::new(6., 0.));
    let minus = Rect::from_min_size(rect.min, Vec2::new(BUTTON, height));
    let label = Rect::from_min_size(
        Pos2::new(rect.right() - LABEL, rect.top()),
        Vec2::new(LABEL, height),
    );
    let plus = Rect::from_min_size(
        Pos2::new(label.left() - BUTTON, rect.top()),
        Vec2::new(BUTTON, height),
    );
    let track = Rect::from_min_max(
        Pos2::new(minus.right() + 7., rect.center().y - 1.5),
        Pos2::new(plus.left() - 7., rect.center().y + 1.5),
    );
    let button = |ui: &mut egui::Ui, at: Rect, id: &str| {
        ui.interact(at, ui.id().with(id), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    let out = button(ui, minus, "zoom-out").on_hover_text("Zoom out · Cmd+-");
    let into = button(ui, plus, "zoom-in").on_hover_text("Zoom in · Cmd+=");
    let menu = button(ui, label.with_max_x(outer.right()), "zoom-level");
    menu.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Zoom level"));
    let drag = ui
        .interact(
            track.expand2(Vec2::new(8., 10.)),
            ui.id().with("zoom-track"),
            Sense::click_and_drag(),
        )
        .on_hover_text("Zoom · Double-click or Cmd+1 fits, Cmd+0 is 100%");
    let mut chosen = None;
    if out.clicked() {
        chosen = Some(ZoomChoice::Moved(stepped(current, fit, false)));
    }
    if into.clicked() {
        chosen = Some(ZoomChoice::Moved(stepped(current, fit, true)));
    }
    if (drag.dragged() || drag.clicked())
        && let Some(p) = drag.interact_pointer_pos()
    {
        let t = ((p.x - track.left()) / track.width()).clamp(0., 1.);
        let x_of = |level: f32| track.left() + to_t(level) * track.width();
        // Fit and 100% are easy to hit: the knob holds on each for a few points.
        let fit_dist = (x_of(fit) - p.x).abs();
        let hundred_dist = if min < 1. && 1. < max {
            (x_of(1.) - p.x).abs()
        } else {
            f32::INFINITY
        };
        chosen = Some(ZoomChoice::Moved(
            if fit_dist < 4. && fit_dist <= hundred_dist {
                0.
            } else if hundred_dist < 4. {
                1.
            } else {
                from_t(t)
            },
        ));
    }
    // A double-click returns to Fit, as it returns other sliders to their
    // default. Its second click also counts as a click on the track, so this
    // comes after the click handling above and replaces that choice. Its first
    // click has already moved the zoom, so each click keeps the click-to-zoom
    // level from before it, for a double-click to put back.
    let before_click = drag.id.with("before-click");
    if drag.double_clicked() {
        let level = ui
            .data(|d| d.get_temp::<f32>(before_click))
            .unwrap_or_else(|| zoom.saved_level());
        chosen = Some(ZoomChoice::Refit(level));
    } else if drag.clicked() {
        ui.data_mut(|d| d.insert_temp(before_click, zoom.saved_level()));
    }
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&menu));
    let menu_hovered = menu.hovered() || open;
    let menu = if open {
        menu
    } else {
        menu.on_hover_text("Zoom level")
    };
    egui::Popup::menu(&menu).show(|ui| {
        crate::app::ui::widgets::menu_width(ui, 120.);
        ui.spacing_mut().item_spacing.y = 0.;
        let near = |level: f32| zoom.on && (zoom.level / level - 1.).abs() < 1e-3;
        if crate::app::ui::widgets::menu_item(ui, "Fit", "", true, !zoom.on) {
            chosen = Some(ZoomChoice::Picked(0.));
            ui.close();
        }
        crate::app::ui::widgets::menu_separator(ui);
        for (level, name) in PRESETS {
            if crate::app::ui::widgets::menu_item(ui, name, "", true, near(level)) {
                chosen = Some(ZoomChoice::Picked(level));
                ui.close();
            }
        }
    });
    let chosen_level = chosen.map(ZoomChoice::level);
    let painter = ui.painter();
    let stroke = |hovered: bool| {
        Stroke::new(
            1.5,
            palette.tone(if hovered { Tone::STRONG } else { Tone::LABEL }),
        )
    };
    let d = 5.;
    let c = minus.center();
    painter.line_segment(
        [c - Vec2::new(d, 0.), c + Vec2::new(d, 0.)],
        stroke(out.hovered()),
    );
    let c = plus.center();
    painter.line_segment(
        [c - Vec2::new(d, 0.), c + Vec2::new(d, 0.)],
        stroke(into.hovered()),
    );
    painter.line_segment(
        [c - Vec2::new(0., d), c + Vec2::new(0., d)],
        stroke(into.hovered()),
    );
    let shown = chosen_level.map_or(current, |l| if l == 0. { fit } else { l });
    let x = track.left() + to_t(shown) * track.width();
    painter.rect_filled(track, 2., palette.tone(Tone::OUTLINE));
    painter.rect_filled(
        Rect::from_min_max(track.min, Pos2::new(x, track.bottom())),
        2.,
        palette.accent(),
    );
    // Ticks at Fit and 100%, where each falls on the track.
    let tick = |level: f32| {
        let tx = track.left() + to_t(level) * track.width();
        painter.line_segment(
            [
                Pos2::new(tx, track.top() - 3.),
                Pos2::new(tx, track.bottom() + 3.),
            ],
            Stroke::new(1., palette.tone(Tone::LABEL)),
        );
        tx
    };
    let x_fit = tick(fit);
    if min < 1. && 1. < max && (track.left() + to_t(1.) * track.width() - x_fit).abs() >= 3. {
        tick(1.);
    }
    painter.circle_filled(Pos2::new(x, track.center().y), 6., Color32::WHITE);
    let text = if chosen_level.map_or(!zoom.on, |l| l == 0.) {
        "Fit".to_owned()
    } else {
        level_text(shown)
    };
    painter.text(
        label.left_center() + Vec2::new(4., 0.),
        egui::Align2::LEFT_CENTER,
        format!("{text} ▾"),
        egui::FontId::proportional(text::SMALL),
        palette.tone(if menu_hovered {
            Tone::STRONG
        } else {
            Tone::LABEL
        }),
    );
    chosen
}

/// A level as the slider names it: whole percent, a tenth below 20% (where
/// 12.5% would round to 13%), and 6.25% kept exact.
fn level_text(level: f32) -> String {
    let percent = level * 100.;
    if (level / MIN_LEVEL - 1.).abs() < 1e-3 {
        "6.25%".to_owned()
    } else if percent < 19.95 && (percent * 10.).round() % 10. != 0. {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.0}%")
    }
}

#[cfg(test)]
mod tests {
    use super::stepped;

    /// Steps multiply the level, stop at 100% and Fit on the way across them,
    /// and zoom out past Fit down to `min_level(fit)`.
    #[test]
    fn zoom_steps_are_a_factor_that_stops_at_100_and_fit() {
        let fit = 0.2;
        let up = stepped(fit, fit, true);
        assert!((up - 0.2 * std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(stepped(0.9, fit, true), 1.);
        assert_eq!(stepped(1.2, fit, false), 1.);
        assert!((stepped(1., fit, true) - std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(stepped(0.25, fit, false), 0.);
        assert_eq!(stepped(16., fit, true), 16.);
        // From Fit itself, zooming out steps below Fit, down to 6.25%.
        let down = stepped(fit, fit, false);
        assert!((down - fit / std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(stepped(0.07, fit, false), 1. / 16.);
        assert_eq!(stepped(1. / 16., fit, false), 1. / 16.);
        // A photo smaller than the view fits above 100%: zooming out from Fit
        // steps down, stops at 100%, and goes on down to 6.25%.
        assert!((stepped(2., 2., false) - 2. / std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(stepped(1.2, 1.2, false), 1.);
        assert!((stepped(1., 1.2, false) - 1. / std::f32::consts::SQRT_2).abs() < 1e-5);
        // Zooming in from below Fit steps on and stops at Fit, not past it
        // nor straight to it.
        assert_eq!(stepped(1., 1.2, true), 0.);
        let up = |l: f32, fit| stepped(l, fit, true);
        assert!((up(0.125, 0.5) - 0.125 * std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(up(0.25, 0.3), 0.);
        assert!((up(0.125, 2.) - 0.125 * std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(up(0.8, 2.), 1.);
        // Fit below 100%, both within the step: Fit comes first going in,
        // 100% going out.
        assert_eq!(up(0.8, 0.9), 0.);
        assert_eq!(stepped(1.1, 0.9, false), 1.);
        assert_eq!(stepped(1.3, 1.2, false), 0.);
        assert_eq!(stepped(0.07, 1.2, false), 1. / 16.);
        // A large photo stops at Fit from above, then steps below it from Fit.
        assert_eq!(stepped(0.25, 0.2, false), 0.);
        assert!((stepped(0.2, 0.2, false) - 0.2 / std::f32::consts::SQRT_2).abs() < 1e-5);
        // A huge one, fitting below 6.25%, stops at Fit from above and then
        // steps down to half Fit without turning back.
        assert!(stepped(0.04, 0.02, false) < 0.04);
        assert!(stepped(0.0625, 0.04, false) < 0.0625);
        assert_eq!(stepped(0.044, 0.04, false), 0.);
        assert!((stepped(0.04, 0.04, false) - 0.04 / std::f32::consts::SQRT_2).abs() < 1e-5);
        assert_eq!(stepped(0.025, 0.04, false), 0.02);
        assert_eq!(stepped(0.02, 0.04, false), 0.02);
        // A tiny one zooms in to the slider's end, twice Fit, and stays there.
        assert!(stepped(14., 10., true) > 14.);
        assert_eq!(stepped(20., 10., true), 20.);
        assert_eq!(stepped(16., 0.2, true), 16.);
        // Across photos from huge to tiny and any level the slider or keys
        // reach, zooming in never shrinks and zooming out never enlarges.
        for fit in [0.01, 0.02, 0.04, 0.1, 0.2, 0.5, 0.9, 1., 1.2, 2., 10., 50.] {
            let mut level: f32 = 1. / 32.;
            while level <= 100. {
                let shown = |l: f32| if l == 0. { fit } else { l };
                let up = shown(stepped(level, fit, true));
                let down = shown(stepped(level, fit, false));
                assert!(up >= level * 0.999, "in from {level} at fit {fit}: {up}");
                assert!(
                    down <= level * 1.001,
                    "out from {level} at fit {fit}: {down}"
                );
                level *= 1.19;
            }
        }
    }

    /// The level beside the slider opens a menu of Fit and preset levels,
    /// some below Fit, and picking one zooms the photo to it.
    #[test]
    fn the_zoom_level_opens_a_menu_of_levels() {
        use crate::app::Editor;
        use crate::app::testing::{centre, labelled};
        use eframe::egui::{self, Pos2, Rect, Vec2};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.json");
        let mut editor = Editor::with_context(&ctx, None, Default::default(), Some(file.clone()));
        editor.core.module = crate::app::Module::Develop;
        editor
            .core
            .document
            .set_image(crate::app::testing::blue_image());
        // Large enough a view that the photo fits above 12.5%.
        editor.view.viewport = Vec2::new(1000., 800.);
        let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(500., 300.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        editor.zoom_controls(ui, 32.)
                    });
                },
            );
            output.textures_delta.clear();
            output
                .platform_output
                .accesskit_update
                .expect("accessibility is on")
        };
        let click = |editor: &mut Editor, label: &str| {
            let tree = frame(editor, vec![]);
            let at = centre(labelled(&tree, label).unwrap_or_else(|| panic!("{label} shown")));
            for pressed in [true, false] {
                frame(
                    editor,
                    vec![
                        egui::Event::PointerMoved(at),
                        egui::Event::PointerButton {
                            pos: at,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let fit = editor.fit_level().expect("the photo's size is known");
        assert!(fit > 0.125, "fits at {fit}");
        for (pick, level) in [
            ("50%", Some(0.5)),
            ("12.5%", Some(0.125)),
            ("6.25%", Some(0.0625)),
            ("Fit", None),
        ] {
            click(&mut editor, "Zoom level");
            click(&mut editor, pick);
            let zoom = editor.view.zoom;
            assert_eq!(zoom.on, level.is_some(), "{pick}");
            if let Some(level) = level {
                assert_eq!(zoom.level, level, "{pick}");
            }
        }
        // The level chosen is kept with the session, fitted or not: the next
        // launch opens at Fit, and a click on the photo zooms to it.
        editor.remember_zoom_level();
        editor.core.session.flush();
        let saved: crate::app::preferences::session::Session =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved.zoom_level, Some(0.0625));
        let reopened = Editor::with_context(&ctx, None, saved, None);
        assert_eq!(reopened.view.zoom.level, 0.0625);
        assert!(!reopened.view.zoom.on);
        // The first frame draws it as it was: nothing to render again.
        assert_eq!(reopened.view.zoom_key, (false, 0.0625));
        // A saved level out of reach reads back within it and isn't written
        // again until the zoom changes; an unreadable one reads as 100%.
        for (saved, read) in [(Some(20.), 16.), (Some(-2.), 1.), (Some(f32::NAN), 1.)] {
            let session = crate::app::preferences::session::Session {
                zoom_level: saved,
                ..Default::default()
            };
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("session.json");
            let mut editor = Editor::with_context(&ctx, None, session, Some(file.clone()));
            assert_eq!(editor.view.zoom.level, read, "{saved:?}");
            editor.remember_zoom_level();
            editor.core.session.flush();
            assert!(!file.exists(), "{saved:?} written again unchanged");
        }
    }

    /// A saved level reads back within the levels a step reaches; none, or
    /// one that is no level, is 100%.
    #[test]
    fn a_saved_zoom_level_reads_back_within_reach() {
        use super::Zoom;
        let level = |l| Zoom::from_session(l).level;
        assert_eq!(level(Some(0.5)), 0.5);
        assert_eq!(level(None), 1.);
        assert_eq!(level(Some(f32::NAN)), 1.);
        assert_eq!(level(Some(-2.)), 1.);
        assert_eq!(level(Some(0.)), 1.);
        assert_eq!(level(Some(1e9)), 16.);
        assert_eq!(level(Some(1e-9)), 1. / 16.);
        assert!(!Zoom::from_session(Some(0.5)).on);
    }

    /// The zoom controls as a photo's toolbar draws them, at Fit, 50% and 1600%,
    /// each with the level's menu closed and open, for `RAWMAKASE_UI_SHOTS`
    /// ([`crate::app::ui::shots`]). The menu opens on a click, which a shot
    /// can't make, so it is drawn here.
    #[test]
    fn shots_of_the_zoom_level_menu() {
        use crate::app::Editor;
        use eframe::egui::{self, Vec2};
        use egui_kittest::kittest::Queryable;
        let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
            return;
        };
        for (name, level, open) in [
            ("zoom-6", 0.0625, false),
            ("zoom-6-menu", 0.0625, true),
            ("zoom-fit", 0., false),
            ("zoom-fit-menu", 0., true),
            ("zoom-50", 0.5, false),
            ("zoom-12-menu", 0.125, true),
            ("zoom-1600", 16., false),
        ] {
            let mut harness = egui_kittest::Harness::builder()
                .with_size(Vec2::new(520., 360.))
                .with_pixels_per_point(2.)
                .wgpu()
                .build_ui_state(
                    |ui, editor: &mut Option<Editor>| {
                        let editor = editor.get_or_insert_with(|| {
                            let text = fastframe_text::detect();
                            crate::app::install_fonts(ui.ctx(), &text);
                            crate::app::ui::icons::install(ui.ctx());
                            let mut e =
                                Editor::with_context(ui.ctx(), None, Default::default(), None);
                            e.core.module = crate::app::Module::Develop;
                            e.view.last_fit = Some(0.2);
                            e.view.zoom.set(level);
                            e
                        });
                        let palette = crate::app::ui::theme::palette(ui.ctx());
                        egui::Panel::bottom("toolbar")
                            .frame(crate::app::develop::toolbar::photo_toolbar_frame(&palette))
                            .show_separator_line(false)
                            .show(ui, |ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| editor.zoom_controls(ui, 32.),
                                );
                            });
                    },
                    None,
                );
            harness.run_steps(4);
            if open {
                harness.get_by_label("Zoom level").click();
                harness.run_steps(4);
            }
            let image = harness.render().expect("wgpu could not draw the shot");
            std::fs::create_dir_all(&dir).expect("the shots folder");
            image
                .save(dir.join(format!("{name}.png")))
                .expect("the shot");
        }
    }

    #[test]
    fn levels_are_named_in_whole_percent_but_below_20() {
        use super::level_text;
        assert_eq!(level_text(0.0625), "6.25%");
        assert_eq!(level_text(0.0884), "8.8%");
        assert_eq!(level_text(0.125), "12.5%");
        assert_eq!(level_text(0.25), "25%");
        assert_eq!(level_text(0.2), "20%");
        assert_eq!(level_text(1. / 3.), "33%");
        assert_eq!(level_text(0.1), "10%");
        assert_eq!(level_text(16.), "1600%");
    }

    /// Dragging the zoom slider left of Fit zooms below Fit down to 6.25%,
    /// snapping cleanly to Fit and 100% on the way.
    #[test]
    fn the_zoom_slider_drags_below_fit_and_snaps_to_fit_and_100() {
        use super::{Zoom, ZoomChoice, zoom_slider};
        use eframe::egui::{self, Pos2, Rect, Vec2};
        let ctx = egui::Context::default();
        let fit = 0.25;
        let width = 236.;
        let height = 32.;
        // Track geometry inside `zoom_slider`: outer=0..236, shrink(6)=6..230,
        // minus=6..26, track.left=33, label=178..230, plus=158..178, track.right=151.
        let track_left = 33.;
        let track_right = 151.;
        let track_y = height / 2.;
        let click_at = |x: f32, zoom: Zoom| {
            let at = Pos2::new(x, track_y);
            let mut chosen = None;
            for events in [
                vec![],
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ] {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(300., 64.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let c = zoom_slider(ui, zoom, Some(fit), width, height);
                        if c.is_some() {
                            chosen = c;
                        }
                    },
                );
                out.textures_delta.clear();
            }
            chosen
        };
        // Far left of the track reaches 6.25% (below Fit).
        let left = click_at(track_left, Zoom::default()).expect("left end");
        assert_eq!(left, ZoomChoice::Moved(0.0625));
        // Between 6.25% and Fit (25%): halfway is 12.5%.
        let mid_below = click_at(
            track_left + (track_right - track_left) * 0.125,
            Zoom::default(),
        )
        .expect("below fit");
        assert!((mid_below.level() - 0.125).abs() < 0.01, "{mid_below:?}");
        // Clicking near Fit's tick (25% of the track) snaps to Fit (0).
        let fit_x = track_left + (track_right - track_left) * 0.25;
        let mut zoomed_out = Zoom::default();
        zoomed_out.on = true;
        zoomed_out.level = 0.0625;
        let at_fit = click_at(fit_x + 2., zoomed_out).expect("snap to fit");
        assert_eq!(at_fit, ZoomChoice::Moved(0.));
        // Clicking near 100%'s tick (50% of the track) snaps to 100%.
        let x100 = track_left + (track_right - track_left) * 0.5;
        let at_100 = click_at(x100 - 2., Zoom::default()).expect("snap to 100");
        assert_eq!(at_100, ZoomChoice::Moved(1.));
        // Clicking the minus button at Fit steps below Fit.
        let minus = click_at(16., Zoom::default()).expect("minus from fit");
        assert!((minus.level() - fit / std::f32::consts::SQRT_2).abs() < 1e-4);
    }

    /// Double-clicking the zoom slider's track returns to Fit, as a double-click
    /// returns other sliders to their default, wherever on the track it lands,
    /// and leaves the click-to-zoom level as it was before the first click.
    #[test]
    fn a_double_click_on_the_zoom_slider_fits() {
        use super::{Zoom, ZoomChoice, zoom_slider};
        use eframe::egui::{self, Pos2, Rect, Vec2};
        let fit = 0.25;
        // Near the right end of the track, far from Fit's tick (see the track
        // geometry in the test above).
        let at = Pos2::new(140., 16.);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let double_click = |mut zoom: Zoom| {
            let ctx = egui::Context::default();
            let mut last = None;
            for events in [
                vec![],
                vec![egui::Event::PointerMoved(at), button(true)],
                vec![button(false)],
                vec![button(true)],
                vec![button(false)],
            ] {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(300., 64.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        // Applied as the toolbar applies it, so the second
                        // click sees what the first one did.
                        match zoom_slider(ui, zoom, Some(fit), 236., 32.) {
                            Some(c @ ZoomChoice::Moved(level)) => {
                                zoom.set_transient(level, fit);
                                last = Some(c);
                            }
                            Some(c @ ZoomChoice::Picked(level)) => {
                                zoom.set(level);
                                last = Some(c);
                            }
                            Some(c @ ZoomChoice::Refit(level)) => {
                                zoom.fit_keeping(level);
                                last = Some(c);
                            }
                            None => {}
                        }
                    },
                );
                out.textures_delta.clear();
            }
            (last, zoom)
        };
        let mut zoomed = Zoom::from_session(Some(2.));
        zoomed.on = true;
        for start in [Zoom::from_session(Some(2.)), zoomed] {
            let (last, end) = double_click(start);
            assert_eq!(last, Some(ZoomChoice::Refit(2.)), "from {start:?}");
            assert!(!end.on, "from {start:?}");
            assert_eq!(end.saved_level(), 2., "from {start:?}");
        }
    }
}
