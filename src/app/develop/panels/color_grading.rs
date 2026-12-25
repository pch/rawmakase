//! Lightroom's Color Grading panel. View buttons pick the 3-Way view (Midtones above,
//! Shadows and Highlights below) or one wheel large (Shadows, Midtones, Highlights or
//! Global). Dragging a wheel's puck sets hue and saturation: Shift keeps the drag to
//! hue or to saturation, whichever it moves along first, Cmd (Ctrl elsewhere) moves
//! the puck finely, and double-clicking resets the wheel. Each wheel's Luminance sits
//! under it, Blending and Balance below them all, and every number can be typed.
//!
//! What a click, press and drag set, and the History steps, are the editing crate's
//! [`color_grading`](crate::edit_session::color_grading) rules. The numbers in degrees
//! and percent, and their limits, are the model's
//! [`color_grading`](crate::model::color_grading). This draws the wheels and turns
//! egui's input into their facts.
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    SliderEvent, SliderStyle, check_escape_drag, clear_escape_drag, edit_context,
    register_escape_drag, set_edit_context, setting_slider, slider_drag_active, slider_styled,
};
use crate::edit_session::color_grading::{
    self as rules, Constraint, HueSat, Pickup, Precision, Region, WheelDrag,
};
use crate::edit_session::history::Step;
use crate::model::color_grading::{
    self as values, HUE_DEGREES, LUMINANCE_PERCENT, SATURATION_PERCENT,
};
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// What the panel shows: the three tonal wheels, or one wheel large.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum GradingView {
    #[default]
    ThreeWay,
    Single(Region),
}

/// The views in the order of Lightroom's buttons.
const VIEWS: [GradingView; 5] = [
    GradingView::ThreeWay,
    GradingView::Single(Region::Shadows),
    GradingView::Single(Region::Midtones),
    GradingView::Single(Region::Highlights),
    GradingView::Single(Region::Global),
];
/// The widest a wheel is in the 3-Way view, and on its own.
const SMALL_WHEEL: f32 = 128.;
const LARGE_WHEEL: f32 = 210.;
/// Pressing this close (in points) to the puck picks it up where it is; pressing
/// elsewhere moves it under the pointer first.
const PUCK_GRAB: f32 = 8.;
/// Height of a region's caption and of each row under a small wheel.
const CAPTION: f32 = 16.;
const ROW: f32 = size::CONTROL;

/// Editable Color Grading target: either global [`Recipe`] or a mask's
/// [`ColorGrading`](crate::model::color_grading::ColorGrading).
pub(in crate::app) trait GradingTarget {
    fn grade_mut(&mut self, region: Region) -> &mut [f32; 3];
    fn blending_mut(&mut self) -> &mut f32;
    fn balance_mut(&mut self) -> &mut f32;
}

impl GradingTarget for Recipe {
    fn grade_mut(&mut self, region: Region) -> &mut [f32; 3] {
        region.grade_mut(self)
    }
    fn blending_mut(&mut self) -> &mut f32 {
        &mut self.effects.blending
    }
    fn balance_mut(&mut self) -> &mut f32 {
        &mut self.effects.balance
    }
}

impl GradingTarget for crate::model::color_grading::ColorGrading {
    fn grade_mut(&mut self, region: Region) -> &mut [f32; 3] {
        self.region_mut(region)
    }
    fn blending_mut(&mut self) -> &mut f32 {
        &mut self.blending
    }
    fn balance_mut(&mut self) -> &mut f32 {
        &mut self.balance
    }
}

/// The global Color Grading panel's contents.
pub(in crate::app) fn color_grading_ui(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut GradingView,
) {
    color_grading_target_ui(ui, step, r, view, None);
}

/// Draws Color Grading wheels, Luminance, Blending and Balance for `target`
/// (global [`Recipe`] or a mask's [`ColorGrading`](crate::model::color_grading::ColorGrading)).
///
/// When `step_prefix` is `Some` (e.g. `"Mask 1: "`), every History step is
/// prefixed with it. Restores [`edit_context`] before returning, and returns
/// whether any wheel, luminance rail, field or slider inside Color Grading is
/// currently being dragged.
pub(in crate::app) fn color_grading_target_ui(
    ui: &mut egui::Ui,
    step: &mut StepName,
    target: &mut impl GradingTarget,
    view: &mut GradingView,
    step_prefix: Option<&str>,
) -> bool {
    let saved_context = edit_context(ui);
    let drag_before = slider_drag_active(ui.ctx());
    view_buttons(ui, view);
    ui.add_space(space::XS);
    let dragging_wheels = match *view {
        GradingView::ThreeWay => three_way(ui, step, target, step_prefix),
        GradingView::Single(region) => single(ui, step, target, region, step_prefix),
    };
    ui.add_space(space::XS);
    let slider_context = match step_prefix {
        Some(prefix) => format!("{prefix}Color Grading"),
        None => "Color Grading".to_string(),
    };
    set_edit_context(ui, &slider_context);
    // The wheels' own sliders stay with them: their rails follow the wheel's color.
    setting_slider(
        ui,
        step,
        ParameterId::GradingBlending,
        target.blending_mut(),
        0.5,
    );
    setting_slider(
        ui,
        step,
        ParameterId::GradingBalance,
        target.balance_mut(),
        0.,
    );
    set_edit_context(ui, &saved_context);
    dragging_wheels || (!drag_before && slider_drag_active(ui.ctx()))
}

fn view_buttons(ui: &mut egui::Ui, view: &mut GradingView) {
    let palette = theme::palette(ui.ctx());
    let size = Vec2::new(30., 24.);
    let gap = 4.;
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.), Sense::hover());
    let total = VIEWS.len() as f32 * (size.x + gap) - gap;
    let mut x = row.center().x - total / 2.;
    for option in VIEWS {
        let name = match option {
            GradingView::ThreeWay => "3-Way",
            GradingView::Single(region) => region.title(),
        };
        let rect = Rect::from_min_size(Pos2::new(x, row.center().y - size.y / 2.), size);
        x += size.x + gap;
        let response = ui
            .interact(rect, ui.id().with(("grading-view", name)), Sense::click())
            .on_hover_text(name);
        let selected = *view == option;
        let label = format!("Color Grading: {name}");
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, &label)
        });
        if selected || response.hovered() {
            ui.painter().rect_filled(
                rect,
                radius::CONTROL,
                palette.tone(if selected { Tone::HOVER } else { Tone::OUTLINE }),
            );
        }
        let color = palette.tone(if selected || response.hovered() {
            Tone::STRONG
        } else {
            Tone::LABEL
        });
        view_icon(ui.painter(), option, rect.center(), color);
        if response.clicked() {
            *view = option;
        }
    }
}

/// Lightroom's button glyphs: three small circles, or one filled with the region's tone.
fn view_icon(painter: &egui::Painter, view: GradingView, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1., color);
    let fill = match view {
        GradingView::ThreeWay => {
            for offset in [Vec2::new(0., -4.), Vec2::new(-5., 4.), Vec2::new(5., 4.)] {
                painter.circle_stroke(c + offset, 3.5, stroke);
            }
            return;
        }
        GradingView::Single(Region::Global) => {
            paint_disc(painter, c, 6., 24, 1);
            painter.circle_stroke(c, 6., stroke);
            return;
        }
        GradingView::Single(Region::Shadows) => Tone::BAR,
        GradingView::Single(Region::Midtones) => Tone::FAINT,
        GradingView::Single(Region::Highlights) => Tone::STRONG,
    };
    painter.circle(c, 6., theme::palette(painter.ctx()).tone(fill), stroke);
}

/// Midtones above, Shadows and Highlights side by side below, each with its numbers.
fn three_way(
    ui: &mut egui::Ui,
    step: &mut StepName,
    target: &mut impl GradingTarget,
    prefix: Option<&str>,
) -> bool {
    let width = ui.available_width();
    let gap = 12.;
    let column = (width - gap) / 2.;
    let diameter = column.min(SMALL_WHEEL);
    let height = CAPTION + diameter + space::XS + ROW + space::XS + ROW;
    let (top, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let centre = Rect::from_center_size(
        Pos2::new(top.center().x, top.center().y),
        Vec2::new(column, height),
    );
    let mut dragging = region_column(ui, step, centre, target, Region::Midtones, diameter, prefix);
    ui.add_space(space::S);
    let (bottom, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let left = Rect::from_min_size(bottom.min, Vec2::new(column, height));
    let right = Rect::from_min_size(
        Pos2::new(bottom.right() - column, bottom.top()),
        Vec2::new(column, height),
    );
    dragging |= region_column(ui, step, left, target, Region::Shadows, diameter, prefix);
    dragging |= region_column(
        ui,
        step,
        right,
        target,
        Region::Highlights,
        diameter,
        prefix,
    );
    dragging
}

/// A small wheel in `rect` under its caption, with its hue and saturation numbers and
/// its Luminance below.
fn region_column(
    ui: &mut egui::Ui,
    step: &mut StepName,
    rect: Rect,
    target: &mut impl GradingTarget,
    region: Region,
    diameter: f32,
    prefix: Option<&str>,
) -> bool {
    let grade = target.grade_mut(region);
    ui.painter().text(
        Pos2::new(rect.center().x, rect.top() + CAPTION / 2.),
        egui::Align2::CENTER_CENTER,
        region.title(),
        egui::FontId::proportional(text::SMALL),
        theme::palette(ui.ctx()).tone(Tone::SOFT),
    );
    let wheel_rect = Rect::from_min_size(
        Pos2::new(rect.center().x - diameter / 2., rect.top() + CAPTION),
        Vec2::splat(diameter),
    );
    let mut dragging = wheel(ui, step, wheel_rect, grade, region, prefix);
    let fields = Rect::from_min_size(
        Pos2::new(rect.left(), wheel_rect.bottom() + space::XS),
        Vec2::new(rect.width(), ROW),
    );
    dragging |= hue_saturation_fields(ui, step, fields, grade, region, prefix);
    let rail = Rect::from_min_size(
        Pos2::new(rect.left(), fields.bottom() + space::XS),
        Vec2::new(rect.width(), ROW),
    );
    dragging |= luminance_rail(ui, step, rail, &mut grade[2], region, prefix);
    dragging
}

/// One large wheel with Hue, Saturation and Luminance sliders.
fn single(
    ui: &mut egui::Ui,
    step: &mut StepName,
    target: &mut impl GradingTarget,
    region: Region,
    prefix: Option<&str>,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let grade = target.grade_mut(region);
    let diameter = ui.available_width().min(LARGE_WHEEL);
    let (row, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), diameter), Sense::hover());
    let dragging = wheel(
        ui,
        step,
        Rect::from_center_size(row.center(), Vec2::splat(diameter)),
        grade,
        region,
        prefix,
    );
    ui.add_space(space::XS);
    ui.push_id(("grade", region), |ui| {
        let wheel = SliderStyle {
            hue_rail: true,
            ..SliderStyle::default()
        };
        if let Some(hue) =
            whole_slider(ui, "Hue", values::hue_degrees(grade[0]), HUE_DEGREES, wheel)
                .and_then(values::hue_from_degrees)
            && hue != grade[0]
        {
            grade[0] = hue;
            name_step(step, prefix, rules::hue_step(region, hue));
        }
        let rail = |gradient| SliderStyle {
            gradient: Some(gradient),
            ..SliderStyle::default()
        };
        let tint = hue_color(grade[0], 1.);
        if let Some(saturation) = whole_slider(
            ui,
            "Saturation",
            values::whole_percent(grade[1]),
            SATURATION_PERCENT,
            rail((palette.tone(Tone::OUTLINE_STRONG), tint)),
        )
        .and_then(values::saturation_from_percent)
            && saturation != grade[1]
        {
            grade[1] = saturation;
            name_step(step, prefix, rules::saturation_step(region, saturation));
        }
        if let Some(luminance) = whole_slider(
            ui,
            "Luminance",
            values::whole_percent(grade[2]),
            LUMINANCE_PERCENT,
            rail((palette.tone(Tone::BAR), palette.tone(Tone::SOFT))),
        )
        .and_then(values::luminance_from_percent)
            && luminance != grade[2]
        {
            grade[2] = luminance;
            name_step(step, prefix, rules::luminance_step(region, luminance));
        }
    });
    dragging
}

/// A slider of the single-wheel view, over the whole degrees or percent the
/// fields beside a small wheel show, `shown`, with 0 as its default: its rail,
/// arrows and number step by whole units. Returns the whole number it was moved
/// or reset to, if it was. The step is the caller's to name, from the value the
/// number sets, as the fields name theirs.
fn whole_slider(
    ui: &mut egui::Ui,
    label: &str,
    shown: f32,
    range: std::ops::RangeInclusive<f32>,
    style: SliderStyle<'_>,
) -> Option<f32> {
    let mut number = shown;
    let style = SliderStyle {
        drag_step: Some(1.),
        number_step: Some(1.),
        ..style
    };
    let event = slider_styled(
        ui,
        &mut StepName::default(),
        label,
        &mut number,
        range,
        0.,
        style,
    );
    // A reset sets 0 even where the number already shows 0: a whole turn of
    // hue, or less than half a unit.
    let reset = matches!(event, SliderEvent::Reset | SliderEvent::Peeked);
    (number != shown || reset).then(|| number.round())
}

/// A single click waits for egui's double-click window before changing the recipe.
/// This keeps a double-click reset to one edit, without an intermediate color in Undo.
#[derive(Clone, Copy)]
struct WheelClick {
    color: HueSat,
    before: [f32; 3],
    deadline: f64,
    frame: u64,
}

/// A hue/saturation wheel filling `rect`. Returns whether the wheel is being dragged.
fn wheel(
    ui: &mut egui::Ui,
    step: &mut StepName,
    rect: Rect,
    grade: &mut [f32; 3],
    region: Region,
    prefix: Option<&str>,
) -> bool {
    let id = ui.id().with(("grade-wheel", region));
    let (just_cancelled, suppress) = check_escape_drag(ui.ctx(), id);
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let center = rect.center();
    let radius = rect.width().min(rect.height()) / 2. - 3.;
    let to_offset = |p: Pos2| <[f32; 2]>::from((p - center) / radius);
    let on_disc = |p: Pos2| p.distance(center) <= radius;
    // Keep the press origin through release (egui clears press_origin on release),
    // including a press and release delivered in the same frame.
    let press_memory = id.with("press-on-disc");
    let mut accepted = ui
        .data(|d| d.get_temp::<bool>(press_memory))
        .unwrap_or(false);
    ui.input(|i| {
        for event in &i.events {
            if let egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } = event
            {
                accepted = on_disc(*pos);
            }
        }
    });
    let primary_down = ui.input(|i| i.pointer.primary_down());
    ui.data_mut(|d| {
        if primary_down {
            d.insert_temp(press_memory, accepted);
        } else {
            d.remove::<bool>(press_memory);
        }
    });
    let before = HueSat::of(grade);
    let modifiers = ui.input(|i| i.modifiers);
    let precision = Precision::with_command(modifiers.command);
    let constraint = Constraint::with_shift(modifiers.shift);
    let memory = id.with("drag");
    let mut drag: Option<WheelDrag> = ui.data(|d| d.get_temp(memory));
    // Discard any leftover drag if the wheel was hidden or unfocused before
    // receiving `drag_stopped()`, so `dragging` can never stick true.
    if !just_cancelled && !response.dragged() && !response.drag_stopped() && drag.take().is_some() {
        clear_escape_drag(ui.ctx(), id);
    }
    let click_memory = id.with("click");
    let mut click: Option<WheelClick> = ui.data_mut(|d| {
        let pending = d.get_temp(click_memory);
        d.remove::<WheelClick>(click_memory);
        pending
    });
    let frame = ui.ctx().cumulative_frame_nr();
    let now = ui.input(|i| i.time);
    // A hidden panel or another edit must not replay a stale click later.
    click = click.filter(|c| c.frame + 1 >= frame && c.before == *grade);
    // The raw input, which still has a key a shortcut took.
    if ui.input(|i| {
        i.raw.events.iter().any(|e| match e {
            egui::Event::PointerButton {
                pos, pressed: true, ..
            } => !on_disc(*pos),
            egui::Event::Key { pressed: true, .. } => true,
            _ => false,
        })
    }) {
        click = None;
    }
    if just_cancelled {
        if let Some(d) = drag.take() {
            d.start().store(grade);
        }
        click = None;
    } else if !suppress {
        if response.double_clicked() && accepted {
            click = None;
            HueSat::NEUTRAL.store(grade);
            drag = None;
            clear_escape_drag(ui.ctx(), id);
        } else if let Some(pointer) = response.interact_pointer_pos() {
            // Any modifier keeps the puck: Shift and Cmd for the drags they change,
            // and today Alt and Ctrl too.
            let pickup =
                |p: Pos2| Pickup::of(before, to_offset(p), radius, PUCK_GRAB, modifiers.any());
            let mut delta = response.drag_delta() / radius;
            if response.clicked()
                && accepted
                && let Some(color) = rules::click(before, to_offset(pointer), pickup(pointer))
            {
                click = Some(WheelClick {
                    color,
                    before: *grade,
                    deadline: now + ui.ctx().options(|o| o.input_options.max_double_click_delay),
                    frame,
                });
            }
            if response.drag_started()
                && accepted
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                click = None;
                drag = Some(WheelDrag::pressed(
                    before,
                    to_offset(origin),
                    pickup(origin),
                ));
                delta = Vec2::from(to_offset(pointer)) - Vec2::from(to_offset(origin));
                register_escape_drag(ui.ctx(), id);
            }
            if response.dragged()
                && let Some(drag) = drag.as_mut()
            {
                drag.update(to_offset(pointer), delta.into(), precision, constraint)
                    .store(grade);
                register_escape_drag(ui.ctx(), id);
            } else if accepted && response.is_pointer_button_down_on() {
                // Register on initial press so Escape arriving on the very
                // first drag frame cancels here instead of closing Masking.
                register_escape_drag(ui.ctx(), id);
            }
        }
        if response.drag_stopped() || (!response.dragged() && !response.is_pointer_button_down_on())
        {
            clear_escape_drag(ui.ctx(), id);
        }
    }
    if let Some(mut pending) = click {
        if now >= pending.deadline && !ui.input(|i| i.pointer.primary_down()) {
            pending.color.store(grade);
        } else {
            pending.frame = frame;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    (pending.deadline - now).max(0.01),
                ));
            ui.data_mut(|d| d.insert_temp(click_memory, pending));
        }
    }
    let start = drag.map_or(before, |d| d.start());
    if response.drag_stopped() || (!just_cancelled && !response.dragged()) {
        drag = None;
    }
    let dragging = !suppress && response.dragged() && drag.is_some();
    ui.data_mut(|d| match drag {
        Some(drag) => {
            d.insert_temp(memory, drag);
        }
        None => d.remove::<WheelDrag>(memory),
    });
    let after = HueSat::of(grade);
    if after != before && !just_cancelled {
        name_step(step, prefix, rules::wheel_step(region, start, after));
    }
    paint_disc(ui.painter(), center, radius, 72, 10);
    let painter = ui.painter();
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(1., theme::palette(ui.ctx()).tone(Tone::BAR)),
    );
    painter.circle_filled(center, 1.5, Color32::from_gray(150));
    let puck = center + Vec2::from(after.offset()) * radius;
    let active = response.hovered() || response.dragged();
    painter.circle(
        puck,
        if active { 6. } else { 5. },
        hue_color(after.hue, after.saturation),
        Stroke::new(1.5, Color32::from_gray(240)),
    );
    response.on_hover_text(format!(
        "{}: drag to set hue and saturation · Shift for hue or saturation only · {} for fine \
         adjustment · double-click to reset",
        region.title(),
        if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        },
    ));
    dragging
}

/// A wheel's hue and saturation as typed or dragged numbers, centred in `rect`.
/// Returns whether either number field is being dragged.
fn hue_saturation_fields(
    ui: &mut egui::Ui,
    step: &mut StepName,
    rect: Rect,
    grade: &mut [f32; 3],
    region: Region,
    prefix: Option<&str>,
) -> bool {
    let narrow = rect.width() < 102.;
    let gap = if narrow { 4. } else { 6. };
    let width = ((rect.width() - gap) / 2.).min(48.);
    let size = Vec2::new(width, 18.);
    // A field is never narrower than egui's interact width and its text, so
    // in a narrow column three digits would push it into its neighbour: keep
    // its minimum to the slot and, there, its padding to the least.
    let spacing = ui.spacing().clone();
    ui.spacing_mut().interact_size.x = width;
    if narrow {
        ui.spacing_mut().button_padding.x = space::XXS;
    }
    let left = Rect::from_min_size(
        Pos2::new(
            rect.center().x - gap / 2. - size.x,
            rect.center().y - size.y / 2.,
        ),
        size,
    );
    let right = left.translate(Vec2::new(size.x + gap, 0.));
    let hue_id = ui.id().with(("grade-hue-field", region));
    let sat_id = ui.id().with(("grade-sat-field", region));
    let (hue_cancelled, hue_suppress) = escape_drag_field_before(ui, hue_id, &mut grade[0]);
    let (sat_cancelled, sat_suppress) = escape_drag_field_before(ui, sat_id, &mut grade[1]);
    let shown = [
        values::hue_degrees(grade[0]),
        values::whole_percent(grade[1]),
    ];
    let [mut degrees, mut percent] = shown;
    let caption = rules::step(region);
    let (hue_name, saturation_name) = (format!("{caption} Hue"), format!("{caption} Saturation"));
    let hue = crate::app::ui::widgets::named(
        ui.put(
            left,
            egui::DragValue::new(&mut degrees)
                .range(HUE_DEGREES)
                .speed(1.)
                .max_decimals(0)
                .custom_parser(typed_number)
                .prefix("H "),
        ),
        &hue_name,
    )
    .on_hover_text(hue_name);
    let saturation = crate::app::ui::widgets::named(
        ui.put(
            right,
            egui::DragValue::new(&mut percent)
                .range(SATURATION_PERCENT)
                .speed(1.)
                .max_decimals(0)
                .custom_parser(typed_number)
                .prefix("S "),
        ),
        &saturation_name,
    )
    .on_hover_text(saturation_name);
    // A field reports a change for text that isn't a number, and an arrow key
    // past its end leaves the number past it. Only a number the field moved
    // within its limits, and that moves the value, sets it: neither names a
    // step, and neither snaps a fractional value the field shows rounded.
    let hue_before = grade[0];
    let hue_dragging =
        escape_drag_field_after(ui, hue_id, &hue, hue_before, hue_cancelled, hue_suppress);
    if !hue_cancelled
        && !hue_suppress
        && hue.changed()
        && degrees.clamp(*HUE_DEGREES.start(), *HUE_DEGREES.end()) != shown[0]
        && let Some(hue) = values::hue_from_degrees(degrees)
        && hue != grade[0]
    {
        grade[0] = hue;
        name_step(step, prefix, rules::hue_step(region, hue));
    }
    let sat_before = grade[1];
    let sat_dragging = escape_drag_field_after(
        ui,
        sat_id,
        &saturation,
        sat_before,
        sat_cancelled,
        sat_suppress,
    );
    if !sat_cancelled
        && !sat_suppress
        && saturation.changed()
        && percent.clamp(*SATURATION_PERCENT.start(), *SATURATION_PERCENT.end()) != shown[1]
        && let Some(saturation) = values::saturation_from_percent(percent)
        && saturation != grade[1]
    {
        grade[1] = saturation;
        name_step(step, prefix, rules::saturation_step(region, saturation));
    }
    *ui.spacing_mut() = spacing;
    hue_dragging || sat_dragging
}

/// Restores a 3-Way numeric `DragValue` field's pre-drag value when Escape
/// cancels an active pointer drag, before the displayed number is computed.
fn escape_drag_field_before(ui: &egui::Ui, id: egui::Id, value: &mut f32) -> (bool, bool) {
    let origin_id = id.with("origin");
    let (just_cancelled, suppress) = check_escape_drag(ui.ctx(), id);
    if just_cancelled && let Some(origin) = ui.data_mut(|d| d.remove_temp::<f32>(origin_id)) {
        *value = origin;
    }
    (just_cancelled, suppress)
}

/// Tracks pre-drag origin and Escape registration for a 3-Way `DragValue`
/// field. Returns whether the field has an active, non-suppressed drag.
fn escape_drag_field_after(
    ui: &egui::Ui,
    id: egui::Id,
    response: &egui::Response,
    before: f32,
    just_cancelled: bool,
    suppress: bool,
) -> bool {
    let origin_id = id.with("origin");
    if just_cancelled {
        return false;
    }
    if suppress {
        if !response.dragged() {
            ui.data_mut(|d| d.remove::<f32>(origin_id));
        }
        return false;
    }
    if response.dragged() {
        ui.data_mut(|d| {
            if d.get_temp::<f32>(origin_id).is_none() {
                d.insert_temp(origin_id, before);
            }
        });
        register_escape_drag(ui.ctx(), id);
        true
    } else {
        if ui.data_mut(|d| d.remove_temp::<f32>(origin_id)).is_some() {
            clear_escape_drag(ui.ctx(), id);
        }
        false
    }
}

#[derive(Clone, Copy)]
struct LuminanceClick {
    value: f32,
    before: f32,
    deadline: f64,
    frame: u64,
}

/// A small wheel's Luminance: a dark-to-light rail with its number, −100 to 100.
/// Returns whether the rail or its number field is being dragged.
fn luminance_rail(
    ui: &mut egui::Ui,
    step: &mut StepName,
    rect: Rect,
    value: &mut f32,
    region: Region,
    prefix: Option<&str>,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let field = Rect::from_min_size(
        Pos2::new(rect.right() - 40., rect.center().y - 9.),
        Vec2::new(40., 18.),
    );
    let area = Rect::from_min_max(rect.min, Pos2::new(field.left() - 4., rect.bottom()));
    let rail = Rect::from_min_max(
        Pos2::new(area.left() + 5., area.center().y - 1.),
        Pos2::new(area.right() - 5., area.center().y + 1.),
    );
    let before = *value;
    let id = ui.id().with(("grade-luminance", region));
    let origin_memory = id.with("origin");
    let (just_cancelled, suppress) = check_escape_drag(ui.ctx(), id);
    let response = ui
        .interact(area, id, Sense::click_and_drag())
        .on_hover_text(format!(
            "{} Luminance: drag · double-click to reset",
            region.title()
        ));
    // As with the wheel, wait out a possible double-click before applying a click.
    let memory = id.with("click");
    let mut click: Option<LuminanceClick> = ui.data_mut(|d| {
        let pending = d.get_temp(memory);
        d.remove::<LuminanceClick>(memory);
        pending
    });
    let frame = ui.ctx().cumulative_frame_nr();
    let now = ui.input(|i| i.time);
    click = click.filter(|c| c.frame + 1 >= frame && c.before == *value);
    // The raw input, which still has a key a shortcut took.
    if ui.input(|i| {
        i.raw.events.iter().any(|e| match e {
            egui::Event::PointerButton {
                pos, pressed: true, ..
            } => !area.contains(*pos),
            egui::Event::Key { pressed: true, .. } => true,
            _ => false,
        })
    }) {
        click = None;
    }
    if just_cancelled {
        if let Some(origin) = ui.data_mut(|d| d.remove_temp::<f32>(origin_memory)) {
            *value = origin;
        }
        click = None;
    } else if !suppress {
        if response.double_clicked() {
            click = None;
            *value = 0.;
            ui.data_mut(|d| d.remove::<f32>(origin_memory));
            clear_escape_drag(ui.ctx(), id);
        } else {
            if response.drag_started() {
                ui.data_mut(|d| d.insert_temp(origin_memory, before));
                register_escape_drag(ui.ctx(), id);
            }
            if (response.dragged() || response.clicked())
                && let Some(p) = response.interact_pointer_pos()
            {
                let target = rules::luminance_at(egui::remap_clamp(
                    p.x,
                    rail.left()..=rail.right(),
                    0. ..=1.,
                ));
                if response.dragged() {
                    click = None;
                    ui.data_mut(|d| {
                        if d.get_temp::<f32>(origin_memory).is_none() {
                            d.insert_temp(origin_memory, before);
                        }
                    });
                    *value = target;
                    register_escape_drag(ui.ctx(), id);
                } else {
                    click = Some(LuminanceClick {
                        value: target,
                        before,
                        deadline: now
                            + ui.ctx().options(|o| o.input_options.max_double_click_delay),
                        frame,
                    });
                }
            }
            if response.drag_stopped() {
                ui.data_mut(|d| d.remove::<f32>(origin_memory));
                clear_escape_drag(ui.ctx(), id);
            } else if !response.dragged()
                && ui
                    .data_mut(|d| d.remove_temp::<f32>(origin_memory))
                    .is_some()
            {
                clear_escape_drag(ui.ctx(), id);
            }
        }
    }
    if let Some(mut pending) = click {
        if now >= pending.deadline && !ui.input(|i| i.pointer.primary_down()) {
            *value = pending.value;
        } else {
            pending.frame = frame;
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    (pending.deadline - now).max(0.01),
                ));
            ui.data_mut(|d| d.insert_temp(memory, pending));
        }
    }
    let field_id = ui.id().with(("grade-lum-field", region));
    let (field_cancelled, field_suppress) = escape_drag_field_before(ui, field_id, value);
    let shown = values::whole_percent(*value);
    let mut percent = shown;
    // As beside the wheel, only a number the field moved sets the value.
    let field_response = crate::app::ui::widgets::named(
        ui.put(
            field,
            egui::DragValue::new(&mut percent)
                .range(LUMINANCE_PERCENT)
                .speed(1.)
                .max_decimals(0)
                .custom_parser(typed_number),
        ),
        &format!("{} Luminance", region.title()),
    );
    let field_before = *value;
    let field_dragging = escape_drag_field_after(
        ui,
        field_id,
        &field_response,
        field_before,
        field_cancelled,
        field_suppress,
    );
    if !field_cancelled
        && !field_suppress
        && field_response.changed()
        && percent.clamp(*LUMINANCE_PERCENT.start(), *LUMINANCE_PERCENT.end()) != shown
        && let Some(typed) = values::luminance_from_percent(percent)
    {
        *value = typed;
    }
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rail.left_top(), palette.tone(Tone::BAR));
    mesh.colored_vertex(rail.right_top(), palette.tone(Tone::SOFT));
    mesh.colored_vertex(rail.right_bottom(), palette.tone(Tone::SOFT));
    mesh.colored_vertex(rail.left_bottom(), palette.tone(Tone::BAR));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    let painter = ui.painter();
    painter.add(mesh);
    let x = egui::lerp(
        rail.left()..=rail.right(),
        rules::luminance_fraction(*value),
    );
    painter.line_segment(
        [
            Pos2::new(rail.center().x, area.center().y - 4.),
            Pos2::new(rail.center().x, area.center().y + 4.),
        ],
        Stroke::new(1., palette.tone(Tone::DISABLED)),
    );
    let thumb = Pos2::new(x, area.center().y);
    painter.circle_filled(thumb, 3.5, palette.tone(Tone::SOFT));
    painter.circle_stroke(thumb, 3.5, Stroke::new(1., palette.tone(Tone::BAR)));
    if *value != before && !just_cancelled && !field_cancelled {
        name_step(step, prefix, rules::luminance_step(region, *value));
    }
    (!suppress && response.dragged()) || field_dragging
}

/// A number typed in a field beside a wheel, read as egui reads it (spaces
/// ignored, U+2212 as a minus sign), except that NaN is no number: egui's limits
/// would turn it into the field's end before the panel saw it.
fn typed_number(text: &str) -> Option<f64> {
    let text: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == '−' { '-' } else { c })
        .collect();
    text.parse().ok().filter(|n: &f64| !n.is_nan())
}

/// Names the step being made with a rule's [`Step`].
fn name_step(step: &mut StepName, prefix: Option<&str>, named: Step) {
    let name = match prefix {
        Some(prefix) => format!("{prefix}{}", named.name),
        None => named.name,
    };
    step.name(name, named.value);
}

/// The color a wheel shows at `hue` and `saturation`: grey at the centre, the hue
/// at the rim, muted as Lightroom's are.
fn hue_color(hue: f32, saturation: f32) -> Color32 {
    let rim = crate::develop::color::hue_rgb(hue).map(|v| (40. + v * 170.) as u8);
    Color32::from_gray(80).lerp_to_gamma(
        Color32::from_rgb(rim[0], rim[1], rim[2]),
        saturation.clamp(0., 1.),
    )
}

/// A disc of every hue and saturation: `sectors` round, `rings` out from the centre.
fn paint_disc(painter: &egui::Painter, center: Pos2, radius: f32, sectors: u32, rings: u32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, hue_color(0., 0.));
    for ring in 1..=rings {
        let saturation = ring as f32 / rings as f32;
        for sector in 0..sectors {
            let hue = sector as f32 / sectors as f32;
            mesh.colored_vertex(
                center + Vec2::from(HueSat::direction(hue)) * radius * saturation,
                hue_color(hue, saturation),
            );
        }
    }
    let at = |ring: u32, sector: u32| 1 + (ring - 1) * sectors + sector % sectors;
    for sector in 0..sectors {
        mesh.add_triangle(0, at(1, sector), at(1, sector + 1));
        for ring in 2..=rings {
            let (a, b) = (at(ring - 1, sector), at(ring - 1, sector + 1));
            let (c, d) = (at(ring, sector), at(ring, sector + 1));
            mesh.add_triangle(a, c, d);
            mesh.add_triangle(a, d, b);
        }
    }
    painter.add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`HueSat::direction`] as an egui vector, for the paths below.
    fn direction(hue: f32) -> Vec2 {
        HueSat::direction(hue).into()
    }

    /// Runs frames of `wheel` in a 200-point square at the window's corner.
    struct Harness {
        ctx: egui::Context,
        time: f64,
        rect: Rect,
        luminance: bool,
        /// Draws the hue and saturation fields in place of the wheel.
        fields: bool,
        /// Draws the single-wheel view of Shadows in place of the wheel.
        single: bool,
        /// The text the last frame drew, and where.
        texts: Vec<(String, Rect)>,
        step: StepName,
        /// A shortcut took this frame's keys before the wheel is drawn.
        keys_taken: bool,
    }
    impl Harness {
        fn new() -> Self {
            let ctx = egui::Context::default();
            let margin = ctx.global_style().spacing.window_margin;
            let corner = Pos2::new(margin.left as f32, margin.top as f32);
            Self {
                ctx,
                time: 0.,
                luminance: false,
                fields: false,
                single: false,
                texts: Vec::new(),
                step: StepName::default(),
                keys_taken: false,
                rect: Rect::from_min_size(corner + Vec2::splat(10.), Vec2::splat(200.)),
            }
        }
        fn frame(
            &mut self,
            grade: &mut [f32; 3],
            mut events: Vec<egui::Event>,
            modifiers: egui::Modifiers,
        ) {
            self.time += 0.5;
            events.insert(0, egui::Event::ModifiersChanged(modifiers));
            let rect = self.rect;
            let mut output = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.))),
                    time: Some(self.time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if self.keys_taken {
                        ui.input_mut(|i| {
                            i.events.retain(|e| !matches!(e, egui::Event::Key { .. }))
                        });
                    }
                    if self.luminance {
                        luminance_rail(
                            ui,
                            &mut self.step,
                            rect,
                            &mut grade[2],
                            Region::Shadows,
                            None,
                        );
                    } else if self.fields {
                        hue_saturation_fields(
                            ui,
                            &mut self.step,
                            rect,
                            grade,
                            Region::Shadows,
                            None,
                        );
                    } else if self.single {
                        let mut r = Recipe::default();
                        *Region::Shadows.grade_mut(&mut r) = *grade;
                        single(ui, &mut self.step, &mut r, Region::Shadows, None);
                        *grade = *Region::Shadows.grade(&r);
                    } else {
                        wheel(ui, &mut self.step, rect, grade, Region::Shadows, None);
                    }
                },
            );
            output.textures_delta.clear();
            self.texts = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) => {
                        Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .collect();
        }
        fn at(&self, offset: Vec2) -> Pos2 {
            self.rect.center() + offset * (self.rect.width() / 2. - 3.)
        }
        fn drag(
            &mut self,
            grade: &mut [f32; 3],
            path: &[Vec2],
            modifiers: egui::Modifiers,
        ) -> Option<(String, String)> {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            };
            let first = self.at(path[0]);
            self.frame(grade, vec![egui::Event::PointerMoved(first)], modifiers);
            self.frame(grade, vec![button(first, true)], modifiers);
            for p in &path[1..] {
                let p = self.at(*p);
                self.frame(grade, vec![egui::Event::PointerMoved(p)], modifiers);
            }
            let step = self.step.given();
            let last = self.at(*path.last().unwrap());
            self.frame(grade, vec![button(last, false)], modifiers);
            step
        }
    }

    #[test]
    fn dragging_a_wheel_sets_hue_and_saturation_and_names_the_step() {
        let mut h = Harness::new();
        let mut grade = [0., 0., 0.25];
        // A press away from the puck moves it there, then it follows the pointer.
        let target = direction(210. / 360.) * 0.4;
        let step = h.drag(
            &mut grade,
            &[Vec2::new(0., -0.5), target * 0.5, target],
            egui::Modifiers::NONE,
        );
        assert_eq!(grade, [210. / 360., 0.4, 0.25]);
        assert_eq!(
            step,
            Some(("Shadow Hue & Saturation".into(), "210 / 40".into()))
        );
        // Shift outwards from the puck: saturation alone, named so.
        let step = h.drag(
            &mut grade,
            &[target, target * 1.2, target * 1.5 + Vec2::new(0.05, 0.)],
            egui::Modifiers::SHIFT,
        );
        assert_eq!(grade[0], 210. / 360.);
        assert!(grade[1] > 0.55 && grade[1] < 0.65, "{grade:?}");
        assert_eq!(step.map(|s| s.0), Some("Shadow Saturation".into()));
        // A plain click moves the puck under the pointer.
        let left = h.at(Vec2::new(-0.3, 0.));
        let press = |pressed| egui::Event::PointerButton {
            pos: left,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.frame(
            &mut grade,
            vec![egui::Event::PointerMoved(left)],
            egui::Modifiers::NONE,
        );
        h.frame(&mut grade, vec![press(true)], egui::Modifiers::NONE);
        h.time -= 0.45;
        h.frame(&mut grade, vec![press(false)], egui::Modifiers::NONE);
        h.frame(&mut grade, vec![], egui::Modifiers::NONE);
        assert_eq!((grade[0], grade[1]), (0.5, 0.3));
        // Double-click resets hue and saturation, not Luminance.
        let at = h.at(Vec2::ZERO);
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.frame(
            &mut grade,
            vec![egui::Event::PointerMoved(at)],
            egui::Modifiers::NONE,
        );
        for pressed in [true, false, true, false] {
            h.time -= 0.45;
            h.frame(&mut grade, vec![click(pressed)], egui::Modifiers::NONE);
        }
        assert_eq!(grade, [0., 0., 0.25]);
    }

    #[test]
    fn empty_corners_ignore_clicks_double_clicks_and_drags() {
        for diameter in [SMALL_WHEEL, LARGE_WHEEL] {
            for corner in [
                Vec2::new(-0.9, -0.9),
                Vec2::new(0.9, -0.9),
                Vec2::new(-0.9, 0.9),
                Vec2::new(0.9, 0.9),
            ] {
                let mut h = Harness::new();
                h.rect = Rect::from_min_size(h.rect.min, Vec2::splat(diameter));
                let original = [0.25, 0.4, 0.2];
                let mut grade = original;
                let at = h.at(corner);
                h.frame(
                    &mut grade,
                    vec![egui::Event::PointerMoved(at)],
                    egui::Modifiers::NONE,
                );
                for pressed in [true, false, true, false] {
                    h.time -= 0.45;
                    h.frame(
                        &mut grade,
                        vec![egui::Event::PointerButton {
                            pos: at,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        }],
                        egui::Modifiers::NONE,
                    );
                    assert_eq!(grade, original);
                }
                h.frame(&mut grade, vec![], egui::Modifiers::NONE);
                assert_eq!(grade, original);
                h.drag(
                    &mut grade,
                    &[corner, Vec2::ZERO, Vec2::new(0.5, 0.)],
                    egui::Modifiers::NONE,
                );
                assert_eq!(grade, original);
                // A drag that starts on the disc can still move beyond its rim.
                h.drag(
                    &mut grade,
                    &[Vec2::ZERO, Vec2::new(1.5, 0.)],
                    egui::Modifiers::NONE,
                );
                assert_eq!(grade, [0., 1., 0.2]);
            }
        }
    }

    #[test]
    fn double_click_reset_undo_restores_the_grade_before_either_click() {
        let mut h = Harness::new();
        let mut history = crate::app::history::History::default();
        let mut recipe = Recipe::default();
        recipe.grading[0] = [0.25, 0.4, 0.2];
        let original = recipe.clone();
        let at = h.at(Vec2::new(-0.5, 0.));
        h.frame(
            &mut recipe.grading[0],
            vec![egui::Event::PointerMoved(at)],
            egui::Modifiers::NONE,
        );
        for pressed in [true, false, true, false] {
            let before = recipe.clone();
            h.time -= 0.45;
            h.frame(
                &mut recipe.grading[0],
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
            if before != recipe {
                if pressed {
                    history.edit_gesture(before);
                } else if history.in_gesture() {
                    history.finish_gesture(&recipe);
                } else {
                    history.record(before, &recipe);
                }
            } else if !pressed {
                history.finish_gesture(&recipe);
            }
        }
        assert_eq!(recipe.grading[0], [0., 0., 0.2]);
        assert_eq!(history.steps().1, 1);
        assert!(history.undo(&mut recipe));
        assert_eq!(recipe, original);
        // No delayed first click may reapply itself after the reset.
        h.frame(&mut recipe.grading[0], vec![], egui::Modifiers::NONE);
        assert_eq!(recipe, original);
    }

    #[test]
    fn luminance_double_click_is_one_undoable_reset() {
        let mut h = Harness::new();
        h.luminance = true;
        let mut history = crate::app::history::History::default();
        let mut recipe = Recipe::default();
        recipe.grading[0] = [0.25, 0.4, -0.3];
        let original = recipe.clone();
        let at = Pos2::new(h.rect.left() + 120., h.rect.center().y);
        h.frame(
            &mut recipe.grading[0],
            vec![egui::Event::PointerMoved(at)],
            egui::Modifiers::NONE,
        );
        for pressed in [true, false, true, false] {
            let before = recipe.clone();
            h.time -= 0.45;
            h.frame(
                &mut recipe.grading[0],
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                egui::Modifiers::NONE,
            );
            if let Some(step) = h.step.take() {
                history.label(step);
            }
            if before != recipe {
                if pressed {
                    history.edit_gesture(before);
                } else if history.in_gesture() {
                    history.finish_gesture(&recipe);
                } else {
                    history.record(before, &recipe);
                }
            } else if !pressed {
                history.finish_gesture(&recipe);
            }
        }
        assert_eq!(recipe.grading[0], [0.25, 0.4, 0.]);
        assert_eq!(history.steps().1, 1);
        assert_eq!(history.steps().0[0].name, "Shadow Luminance");
        assert!(history.undo(&mut recipe));
        assert_eq!(recipe, original);
        h.frame(&mut recipe.grading[0], vec![], egui::Modifiers::NONE);
        assert_eq!(recipe, original);
    }

    #[test]
    fn luminance_single_click_and_drag_still_set_the_value() {
        let mut h = Harness::new();
        h.luminance = true;
        let mut grade = [0.25, 0.4, -0.3];
        let at = Pos2::new(h.rect.left() + 120., h.rect.center().y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.frame(
            &mut grade,
            vec![egui::Event::PointerMoved(at)],
            egui::Modifiers::NONE,
        );
        h.frame(&mut grade, vec![button(at, true)], egui::Modifiers::NONE);
        h.time -= 0.45;
        h.frame(&mut grade, vec![button(at, false)], egui::Modifiers::NONE);
        h.frame(&mut grade, vec![], egui::Modifiers::NONE);
        assert_eq!(grade, [0.25, 0.4, 0.58]);
        // Dragging remains immediate, even outside the rail's ends.
        h.frame(&mut grade, vec![button(at, true)], egui::Modifiers::NONE);
        let left = Pos2::new(h.rect.left(), at.y);
        h.frame(
            &mut grade,
            vec![egui::Event::PointerMoved(left)],
            egui::Modifiers::NONE,
        );
        assert_eq!(grade, [0.25, 0.4, -1.]);
        h.frame(&mut grade, vec![button(left, false)], egui::Modifiers::NONE);
    }

    #[test]
    fn grading_from_the_wheel_renders_as_the_same_numbers_typed() {
        // The wheel stores into the recipe's existing fields: a grade set by dragging
        // equals one set with the sliders, so the pipeline sees the same recipe.
        let mut h = Harness::new();
        let mut grade = [0.; 3];
        h.drag(
            &mut grade,
            &[Vec2::ZERO, direction(40. / 360.) * 0.25],
            egui::Modifiers::NONE,
        );
        let mut dragged = Recipe::default();
        *Region::Shadows.grade_mut(&mut dragged) = grade;
        let mut typed = Recipe::default();
        typed.grading[0] = [40. / 360., 0.25, 0.];
        assert_eq!(dragged, typed);
    }

    #[test]
    fn a_field_edit_that_changes_nothing_names_no_step() {
        let key = |key| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let (up, down) = (key(egui::Key::ArrowUp), key(egui::Key::ArrowDown));
        let typed = || egui::Event::Text("x".into());
        // Tab focuses the hue field, Tab again the saturation field. An arrow
        // within the limits names its step; one past the hue field's end, or
        // text that isn't a number, changes nothing, so no step may be named.
        for (start, tabs, input, named) in [
            ([0.5, 0.3, 0.], 1, up.clone(), Some(("Shadow Hue", "181"))),
            ([0., 0.3, 0.], 1, down, None),
            ([359. / 360., 0.3, 0.], 1, up.clone(), None),
            ([0.5, 0.31, 0.], 2, up, Some(("Shadow Saturation", "32"))),
            ([0.5, 0.3, 0.], 1, typed(), None),
            ([0.5, 0.3, 0.], 2, typed(), None),
        ] {
            let mut h = Harness::new();
            h.fields = true;
            let mut grade = start;
            h.frame(&mut grade, vec![], egui::Modifiers::NONE);
            for _ in 0..tabs {
                h.frame(&mut grade, vec![key(egui::Key::Tab)], egui::Modifiers::NONE);
            }
            let what = format!("{start:?} {input:?}");
            h.frame(&mut grade, vec![input], egui::Modifiers::NONE);
            let given = h.step.given();
            assert_eq!(
                given.as_ref().map(|(n, v)| (n.as_str(), v.as_str())),
                named,
                "{what}"
            );
            if named.is_none() {
                assert_eq!(grade, start, "{what}");
            }
        }
    }

    #[test]
    fn a_key_a_shortcut_took_still_cancels_a_pending_click() {
        // A rating key takes its press out of the frame before the panels draw;
        // the click waiting for a double-click must still be dropped.
        let mut h = Harness::new();
        let mut grade = [0., 0., 0.];
        let left = h.at(Vec2::new(-0.3, 0.));
        let press = |pressed| egui::Event::PointerButton {
            pos: left,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.frame(
            &mut grade,
            vec![egui::Event::PointerMoved(left)],
            egui::Modifiers::NONE,
        );
        h.frame(&mut grade, vec![press(true)], egui::Modifiers::NONE);
        h.time -= 0.45;
        h.frame(&mut grade, vec![press(false)], egui::Modifiers::NONE);
        h.time -= 0.45;
        h.keys_taken = true;
        let key = egui::Event::Key {
            key: egui::Key::Num3,
            physical_key: Some(egui::Key::Num3),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        h.frame(&mut grade, vec![key], egui::Modifiers::NONE);
        h.keys_taken = false;
        h.frame(&mut grade, vec![], egui::Modifiers::NONE);
        assert_eq!((grade[0], grade[1]), (0., 0.));
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Focuses a field with `tabs` presses of Tab, sends `input`, and returns the
    /// grade and the step named.
    fn field_input(
        start: [f32; 3],
        luminance: bool,
        tabs: usize,
        input: egui::Event,
    ) -> ([f32; 3], Option<(String, String)>) {
        let mut h = Harness::new();
        h.fields = !luminance;
        h.luminance = luminance;
        let mut grade = start;
        h.frame(&mut grade, vec![], egui::Modifiers::NONE);
        for _ in 0..tabs {
            h.frame(&mut grade, vec![key(egui::Key::Tab)], egui::Modifiers::NONE);
        }
        h.frame(&mut grade, vec![input], egui::Modifiers::NONE);
        (grade, h.step.given())
    }

    /// Tab presses that focus the hue field, the saturation field and the
    /// Luminance field.
    const HUE: (bool, usize) = (false, 1);
    const SATURATION: (bool, usize) = (false, 2);
    const LUMINANCE: (bool, usize) = (true, 2);

    #[test]
    fn the_arrows_step_saturation_and_luminance_by_one() {
        let up = || key(egui::Key::ArrowUp);
        for (field, start, name, value, stored) in [
            (SATURATION, [0.5, 0.3, 0.], "Shadow Saturation", "31", 0.31),
            (SATURATION, [0.5, 0.31, 0.], "Shadow Saturation", "32", 0.32),
            (LUMINANCE, [0.5, 0.3, 0.3], "Shadow Luminance", "31", 0.31),
            (LUMINANCE, [0.5, 0.3, 0.31], "Shadow Luminance", "32", 0.32),
        ] {
            let (grade, given) = field_input(start, field.0, field.1, up());
            let slot = if field.0 { 2 } else { 1 };
            assert_eq!(given, Some((name.into(), value.into())), "{start:?}");
            assert_eq!(grade[slot], stored, "{start:?}");
        }
    }

    #[test]
    fn junk_or_nan_typed_over_a_field_changes_nothing() {
        // Fractional values, as the single-wheel view or a typed half leaves them.
        // NaN parses as a number, which egui's limits would make the field's end.
        let start = [12.3 / 360., 0.303, -0.303];
        for typed in ["x", "-", "e", "nan", "NaN", "-nan"] {
            for field in [HUE, SATURATION, LUMINANCE] {
                let (grade, given) =
                    field_input(start, field.0, field.1, egui::Event::Text(typed.into()));
                assert_eq!((grade, given), (start, None), "{typed:?} {field:?}");
            }
        }
    }

    #[test]
    fn the_hue_field_stops_short_of_360_where_the_wheel_shows_0() {
        // Typed 360 or more is held to 359: 360 is the wheel's 0.
        for typed in ["360", "400", "inf"] {
            let (grade, given) = field_input(
                [0.5, 0.3, 0.],
                HUE.0,
                HUE.1,
                egui::Event::Text(typed.into()),
            );
            assert_eq!(grade[0], 359. / 360., "{typed}");
            assert_eq!(given, Some(("Shadow Hue".into(), "359".into())), "{typed}");
        }
        // A hue of a whole turn, as a file may hold, shows 0 as the wheel does, and
        // the arrows step on from there.
        assert_eq!(values::hue_degrees(1.), 0.);
        assert_eq!(values::hue_degrees(359.7 / 360.), 0.);
        let (grade, given) = field_input([1., 0.3, 0.], HUE.0, HUE.1, key(egui::Key::ArrowUp));
        assert_eq!(grade[0], 1. / 360.);
        assert_eq!(given, Some(("Shadow Hue".into(), "1".into())));
    }

    #[test]
    fn the_single_wheel_view_stores_whole_degrees_and_percent() {
        // Up over a hovered slider steps it by one shown unit; from a fractional
        // value it lands on a whole one, as the three-wheel fields store.
        for (label, slot, stored, name, value) in [
            ("Hue", 0, 13. / 360., "Shadow Hue", "13"),
            ("Saturation", 1, 0.31, "Shadow Saturation", "31"),
            ("Luminance", 2, -0.29, "Shadow Luminance", "-29"),
        ] {
            let mut h = Harness::new();
            h.single = true;
            let mut grade = [12.3 / 360., 0.303, -0.303];
            h.frame(&mut grade, vec![], egui::Modifiers::NONE);
            let at = h
                .texts
                .iter()
                .find(|(t, _)| t == label)
                .map(|(_, rect)| rect.center())
                .unwrap_or_else(|| panic!("no {label} label in {:?}", h.texts));
            h.frame(
                &mut grade,
                vec![egui::Event::PointerMoved(at)],
                egui::Modifiers::NONE,
            );
            h.frame(
                &mut grade,
                vec![key(egui::Key::ArrowUp)],
                egui::Modifiers::NONE,
            );
            assert_eq!(grade[slot], stored, "{label}: {grade:?}");
            assert_eq!(h.step.given(), Some((name.into(), value.into())), "{label}");
        }
    }

    /// Where the single-wheel view drew `label`, and the number beside it.
    fn single_slider(h: &Harness, label: &str) -> (Rect, Pos2) {
        let label_rect = h
            .texts
            .iter()
            .find(|(t, _)| t == label)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("no {label} label in {:?}", h.texts));
        let number = h
            .texts
            .iter()
            .filter(|(_, rect)| {
                (rect.center().y - label_rect.center().y).abs() < 4.
                    && rect.left() > label_rect.right() + 40.
            })
            .map(|(_, rect)| rect.center())
            .next()
            .unwrap_or_else(|| panic!("no number beside {label} in {:?}", h.texts));
        (label_rect, number)
    }

    fn click(h: &mut Harness, grade: &mut [f32; 3], at: Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.frame(
            grade,
            vec![egui::Event::PointerMoved(at)],
            egui::Modifiers::NONE,
        );
        h.frame(grade, vec![button(true)], egui::Modifiers::NONE);
        h.time -= 0.45;
        h.frame(grade, vec![button(false)], egui::Modifiers::NONE);
    }

    #[test]
    fn the_single_wheel_numbers_step_by_one_with_the_arrows() {
        // The number beside each slider, clicked to focus it, then an arrow.
        for (label, slot, stored, value) in [
            ("Hue", 0, 13. / 360., "13"),
            ("Saturation", 1, 0.31, "31"),
            ("Luminance", 2, 0.31, "31"),
        ] {
            let mut h = Harness::new();
            h.single = true;
            let mut grade = [12. / 360., 0.3, 0.3];
            h.frame(&mut grade, vec![], egui::Modifiers::NONE);
            let (_, number) = single_slider(&h, label);
            click(&mut h, &mut grade, number);
            h.frame(
                &mut grade,
                vec![key(egui::Key::ArrowUp)],
                egui::Modifiers::NONE,
            );
            assert_eq!(grade[slot], stored, "{label}: {grade:?}");
            assert_eq!(
                h.step.given().map(|(_, v)| v),
                Some(value.into()),
                "{label}"
            );
        }
    }

    #[test]
    fn a_single_wheel_reset_clears_a_value_that_shows_as_zero() {
        // A whole turn of hue, or a value under half a unit, shows 0; a
        // double-click on the slider's name still sets it to 0. (One on the
        // rail moves the knob to the pointer with its first click.)
        for (label, slot) in [("Hue", 0), ("Saturation", 1), ("Luminance", 2)] {
            let mut h = Harness::new();
            h.single = true;
            let mut grade = [1., 0.004, -0.004];
            h.frame(&mut grade, vec![], egui::Modifiers::NONE);
            let (label_rect, _) = single_slider(&h, label);
            let name = label_rect.center();
            let button = |pressed| egui::Event::PointerButton {
                pos: name,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            h.frame(
                &mut grade,
                vec![egui::Event::PointerMoved(name)],
                egui::Modifiers::NONE,
            );
            // A twentieth of a second between the presses and releases.
            for pressed in [true, false, true, false] {
                h.time -= 0.45;
                h.frame(&mut grade, vec![button(pressed)], egui::Modifiers::NONE);
            }
            assert_eq!(grade[slot], 0., "{label}: {grade:?}");
            assert!(grade[slot].is_sign_positive(), "{label}: {grade:?}");
        }
    }

    #[test]
    fn an_arrow_past_a_fields_end_keeps_a_fractional_value() {
        let (up, down) = (|| key(egui::Key::ArrowUp), || key(egui::Key::ArrowDown));
        for (field, start, input) in [
            (HUE, [359.4 / 360., 0.3, 0.], up()),
            (HUE, [1., 0.3, 0.], down()),
            (HUE, [0.4 / 360., 0.3, 0.], down()),
            (SATURATION, [0.5, 0.996, 0.], up()),
            (SATURATION, [0.5, 0.004, 0.], down()),
            (LUMINANCE, [0.5, 0.3, 0.996], up()),
            (LUMINANCE, [0.5, 0.3, -0.996], down()),
        ] {
            let what = format!("{field:?} {start:?} {input:?}");
            assert_eq!(
                field_input(start, field.0, field.1, input),
                (start, None),
                "{what}"
            );
        }
    }
}
