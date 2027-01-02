//! A mask's Point Color section: the same panel as the Color Mixer's Point Color tab, on
//! the mask's own swatches, with a dropper that leaves Masking open.
use crate::app::Editor;
use crate::app::develop::panels::point_color_panel::point_color_panel;
use crate::app::develop::state::{PointColorView, Tool};
use crate::app::develop::step_name::StepName;
use crate::app::develop::tools::mask_tool::MaskEyedropper;
use crate::model::masks::{MaskGroup, MaskId};
use eframe::egui;

/// What a mask's Point Color steps are called in History.
pub(in crate::app) fn step_name(mask_name: &str) -> String {
    format!("{mask_name}: Point Color")
}

/// Draws `mask`'s swatches and the selected one's controls; returns whether the dropper
/// was clicked. In black & white (`renders_color` is false) the section is off, as the
/// photo's Point Color tab is.
pub(super) fn section(
    ui: &mut egui::Ui,
    step: &mut StepName,
    mask: &mut MaskGroup,
    view: &mut PointColorView,
    mask_name: &str,
    renders_color: bool,
    picking: bool,
) -> bool {
    if !renders_color {
        super::mask_tool::note(ui, "Point Color has no effect in black & white.");
    }
    ui.add_enabled_ui(renders_color, |ui| {
        point_color_panel(
            ui,
            step,
            &mut mask.point_colors,
            view,
            &step_name(mask_name),
            picking,
        )
    })
    .inner
}

impl Editor {
    /// The mask whose Point Color dropper is out, where Masking shows the edited photo.
    pub(in crate::app) fn point_color_pick_mask(&self) -> Option<usize> {
        let id = self.view.masking.point_color_pick().filter(|_| {
            self.view.is(Tool::Mask)
                && self.core.module == crate::app::Module::Develop
                && !self.view.compare.before_only()
        })?;
        self.core.document.edit.mask_index(id)
    }
    /// Takes up the dropper for `mask`'s swatches, or puts it away.
    pub(super) fn toggle_mask_point_color_pick(&mut self, mask: MaskId) {
        let pick = (self.view.masking.point_color_pick() != Some(mask)).then_some(mask);
        self.take_mask_eyedropper(pick.map(MaskEyedropper::PointColor));
    }
}
