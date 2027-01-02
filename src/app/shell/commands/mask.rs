//! Control commands for creating, combining, inverting, and deleting masks.
use crate::app::Editor;
use crate::app::develop::tools::mask_tool::SampleDeferred;
use crate::app::develop::tools::subject_mask::{Feature, Target as SelectionTarget};
use crate::app::shell::commands::{Error, Outcome, Result};
use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
use rawmakase_protocol::request::{MaskColorSample, MaskOp as WireMaskOp, MaskSource};

fn map_op(op: WireMaskOp) -> MaskOp {
    match op {
        WireMaskOp::Add => MaskOp::Add,
        WireMaskOp::Subtract => MaskOp::Subtract,
        WireMaskOp::Intersect => MaskOp::Intersect,
    }
}

fn feature_of_source(source: &MaskSource) -> Option<Feature> {
    match source {
        MaskSource::Subject => Some(Feature::Subject),
        MaskSource::Sky => Some(Feature::Sky),
        MaskSource::Background => Some(Feature::Background),
        _ => None,
    }
}

impl Editor {
    fn require_editable_masks(&self) -> Result<()> {
        self.require_develop()?;
        if self.core.document.edit.save_state().is_protected() {
            return Err(Error::new(
                "protected",
                "This edit is protected and cannot be changed here",
            ));
        }
        Ok(())
    }

    fn build_mask_shape(&mut self, source: MaskSource) -> Result<MaskShape> {
        source
            .validate()
            .map_err(|e| Error::new("invalid_request", e))?;
        match source {
            MaskSource::Subject | MaskSource::Sky | MaskSource::Background => {
                Err(Error::new("invalid_request", "AI masks run asynchronously"))
            }
            MaskSource::EntireImage => Ok(MaskShape::EntireImage),
            MaskSource::LuminanceRange { low, high, falloff } => {
                Ok(MaskShape::LuminanceRange { low, high, falloff })
            }
            MaskSource::ColorRange { amount, .. } => {
                let requested = source.color_samples();
                let mut samples = Vec::with_capacity(requested.len());
                for sample in requested {
                    let sampled = match sample {
                        MaskColorSample::Point(at) => self.sample_color_point(at),
                        MaskColorSample::Area(rect) => self.sample_color_area(rect),
                    };
                    match sampled {
                        Ok(Some(color)) => samples.push(color),
                        Ok(None) => {
                            return Err(Error::new(
                                "not_ready",
                                "Could not sample color from the developed photo",
                            ));
                        }
                        Err(SampleDeferred) => {
                            return Err(Error::new(
                                "not_ready",
                                "Sample again once the scan's dust is healed",
                            ));
                        }
                    }
                }
                Ok(MaskShape::ColorRange { samples, amount })
            }
            MaskSource::Linear { from, to } => Ok(MaskShape::Linear { from, to }),
            MaskSource::Radial {
                center,
                radii,
                angle,
                feather,
            } => Ok(MaskShape::Radial {
                center,
                radii,
                angle,
                feather,
            }),
        }
    }

    pub(in crate::app) fn command_create_mask(
        &mut self,
        name: Option<String>,
        source: MaskSource,
    ) -> Result<Outcome> {
        self.require_editable_masks()?;
        source
            .validate()
            .map_err(|e| Error::new("invalid_request", e))?;
        let name = match name {
            Some(custom) => {
                let fitted = crate::model::masks::fit_name(custom.trim())
                    .trim_end()
                    .to_owned();
                if fitted.is_empty() {
                    return Err(Error::new("invalid_request", "name must not be empty"));
                }
                let existing =
                    crate::model::masks::display_names(&self.core.document.edit.recipe().masks);
                if existing.iter().any(|n| n == &fitted) {
                    return Err(Error::new(
                        "already_exists",
                        format!("Another mask is already named \"{fitted}\""),
                    ));
                }
                Some(fitted)
            }
            None => None,
        };
        if let Some(feature) = feature_of_source(&source) {
            let selection_id =
                self.start_control_selection(feature, SelectionTarget::NewMask, name)?;
            return Ok(Outcome::Mask {
                mask: None,
                component: None,
                selection_id: Some(selection_id),
                status: "running",
            });
        }
        let shape = self.build_mask_shape(source)?;
        let component = MaskComponent::new(shape);
        let group_name = match name {
            Some(custom) => custom,
            None => crate::model::masks::new_name(
                &self.core.document.edit.recipe().masks,
                component.shape.kind(),
            ),
        };
        let group = MaskGroup {
            name: group_name,
            components: vec![component],
            ..Default::default()
        };
        group
            .validate()
            .map_err(|e| Error::new("invalid_request", e.to_string()))?;
        let mut preview_masks = self.core.document.edit.recipe().masks.clone();
        let index = crate::model::masks::add_mask(&mut preview_masks, group.clone())
            .map_err(|full| Error::new("limit_reached", full.message()))?;
        self.ensure_aspect_read();
        self.view.masking.end_drag();
        self.change_edit(None, |r| {
            let _ = crate::model::masks::add_mask(&mut r.masks, group);
        });
        self.select_mask(Some(index), Some(0));
        Ok(Outcome::Mask {
            mask: Some(index),
            component: Some(0),
            selection_id: None,
            status: "completed",
        })
    }

    pub(in crate::app) fn command_add_mask_component(
        &mut self,
        mask_index: usize,
        op: WireMaskOp,
        source: MaskSource,
    ) -> Result<Outcome> {
        self.require_editable_masks()?;
        source
            .validate()
            .map_err(|e| Error::new("invalid_request", e))?;
        if mask_index >= self.core.document.edit.recipe().masks.len() {
            return Err(Error::new(
                "not_found",
                format!("Mask {mask_index} does not exist"),
            ));
        }
        let op = map_op(op);
        if let Some(feature) = feature_of_source(&source) {
            let mask_id = self.core.document.edit.mask_id(mask_index).ok_or_else(|| {
                Error::new("not_found", format!("Mask {mask_index} does not exist"))
            })?;
            let selection_id = self.start_control_selection(
                feature,
                SelectionTarget::Component { mask: mask_id, op },
                None,
            )?;
            if self.selected_mask() == Some(mask_index) {
                self.compose_selected_mask();
            }
            return Ok(Outcome::Mask {
                mask: Some(mask_index),
                component: None,
                selection_id: Some(selection_id),
                status: "running",
            });
        }
        let shape = self.build_mask_shape(source)?;
        let mut component = MaskComponent::new(shape);
        component.op = op;
        let mut preview_group = self.core.document.edit.recipe().masks[mask_index].clone();
        let component_index = preview_group
            .add_component(component)
            .map_err(|full| Error::new("limit_reached", full.message()))?;
        preview_group
            .validate()
            .map_err(|e| Error::new("invalid_request", e.to_string()))?;
        self.ensure_aspect_read();
        self.view.masking.end_drag();
        self.change_edit(None, |r| {
            if let Some(mask) = r.masks.get_mut(mask_index) {
                *mask = preview_group;
            }
        });
        self.select_mask(Some(mask_index), Some(component_index));
        self.composed_selected_mask();
        Ok(Outcome::Mask {
            mask: Some(mask_index),
            component: Some(component_index),
            selection_id: None,
            status: "completed",
        })
    }

    pub(in crate::app) fn command_invert_mask(
        &mut self,
        mask_index: usize,
        component: Option<usize>,
    ) -> Result<Outcome> {
        self.require_editable_masks()?;
        let masks = &self.core.document.edit.recipe().masks;
        let Some(mask) = masks.get(mask_index) else {
            return Err(Error::new(
                "not_found",
                format!("Mask {mask_index} does not exist"),
            ));
        };
        if let Some(c) = component
            && c >= mask.components.len()
        {
            return Err(Error::new(
                "not_found",
                format!("Component {c} does not exist on mask {mask_index}"),
            ));
        }
        self.ensure_aspect_read();
        self.change_edit(None, |r| {
            if let Some(mask) = r.masks.get_mut(mask_index) {
                match component {
                    Some(c) => {
                        if let Some(part) = mask.components.get_mut(c) {
                            part.invert ^= true;
                        }
                    }
                    None => mask.invert ^= true,
                }
            }
        });
        Ok(Outcome::Mask {
            mask: Some(mask_index),
            component,
            selection_id: None,
            status: "completed",
        })
    }

    pub(in crate::app) fn command_delete_mask(
        &mut self,
        mask_index: usize,
        component: Option<usize>,
    ) -> Result<Outcome> {
        self.require_editable_masks()?;
        let masks = &self.core.document.edit.recipe().masks;
        let Some(mask) = masks.get(mask_index) else {
            return Err(Error::new(
                "not_found",
                format!("Mask {mask_index} does not exist"),
            ));
        };
        if let Some(c) = component
            && c >= mask.components.len()
        {
            return Err(Error::new(
                "not_found",
                format!("Component {c} does not exist on mask {mask_index}"),
            ));
        }
        let deleted_mask = component.is_none() || mask.components.len() == 1;
        self.ensure_aspect_read();
        self.view.masking.end_drag();
        // Flush any earlier pending steps (such as a remembered crop) before
        // recording this control deletion as an unsynced undo step so Auto Sync
        // never alters masks on other selected photos.
        self.sync_undo();
        match component {
            Some(c) => self.remove_component_direct(mask_index, c),
            None => self.delete_mask_direct(mask_index),
        }
        let _ = self.record_unsynced_steps();
        Ok(Outcome::Mask {
            mask: Some(mask_index),
            component: (!deleted_mask).then_some(component).flatten(),
            selection_id: None,
            status: "completed",
        })
    }
}
