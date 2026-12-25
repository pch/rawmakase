//! `Editor` and session integration for Develop's vectorscope.
use crate::app::Editor;
use crate::app::develop::vectorscope::{
    DEFAULT_SIDE, Frame, Key, MAX_SAVED_SIDE, MIN_SIDE, VectorscopeView,
};
use crate::app::preferences::session::VectorscopeLayout;
use crate::app::worker::ScopeFrame;
use crate::camera_data::CameraImage;
use crate::model::recipe::Recipe;
use std::sync::Arc;

pub(in crate::app) fn view_from_session(s: &VectorscopeLayout) -> VectorscopeView {
    VectorscopeView {
        shown: s.shown,
        skin_wedge: s.skin_wedge,
        zoomed: s.zoomed,
        side: s
            .side
            .map_or(DEFAULT_SIDE, |side| side.clamp(MIN_SIDE, MAX_SAVED_SIDE)),
        // The outline, since removed, showed the reference's trace too.
        reference_trace: s.reference_color || s.reference_outline,
        mask_only: !s.whole_photo_with_mask,
    }
}

pub(in crate::app) fn view_to_session(view: VectorscopeView) -> VectorscopeLayout {
    VectorscopeLayout {
        shown: view.shown,
        skin_wedge: view.skin_wedge,
        zoomed: view.zoomed,
        reference_outline: false,
        reference_color: view.reference_trace,
        side: (view.side != DEFAULT_SIDE).then_some(view.side),
        whole_photo_with_mask: !view.mask_only,
    }
}

impl Editor {
    /// The vectorscope due for the edit shown: of the preview's latest frame of the
    /// whole photo, with the decoded photo, or `None` before the photo opens is
    /// rendered with the scope shown. While the Mask tool has a mask selected, and
    /// Selected Mask Only is on, it is of what that mask selects
    /// ([`Self::scope_mask`]), if the frame's edit has it.
    ///
    /// The mask's index is into the edit's masks. A frame rendered before a mask
    /// was added or deleted lists them differently, and the same index there
    /// may be a neighboring mask, or none. Until a frame with as many masks as
    /// the settings on screen render arrives, the scope already asked for stays
    /// due, or without one, the whole photo's.
    pub(in crate::app) fn vectorscope_due(&self) -> Option<(Key, Arc<CameraImage>)> {
        use crate::model::panels::{Panel, PanelState};
        let image = self.core.document.full()?;
        let frame = self.preview.scope.as_ref()?;
        if !std::ptr::eq(frame.image().as_ptr(), Arc::as_ptr(image)) {
            return None;
        }
        let whole =
            Key::of_frame(frame).with_filters(self.core.extensions.filters.resolve(frame.recipe()));
        let wanted = self.scope_mask();
        // With the Masks panel off, the frames render none.
        let shown = self.settings_on_screen();
        let rendered = match shown.panels.state(Panel::Masks) {
            PanelState::On => shown.masks.len(),
            PanelState::Off => 0,
        };
        if wanted.is_some() && frame.recipe().masks.len() != rendered {
            let kept = self
                .core
                .vectorscope
                .requested()
                .filter(|k| k.same_photo(&whole));
            return Some((kept.cloned().unwrap_or(whole), image.clone()));
        }
        let mask = wanted.filter(|i| *i < frame.recipe().masks.len());
        Some((whole.of_mask(mask), image.clone()))
    }
    /// Keeps `scope`, a frame of the open photo's whole render with `recipe` under
    /// `sdr_rendition` and `ai`, for the vectorscope. A whole render without one,
    /// asked for while the scope was hidden, leaves none, so a scope shown again
    /// never measures an earlier edit.
    pub(in crate::app) fn keep_scope_frame(
        &mut self,
        recipe: Option<&Recipe>,
        sdr_rendition: crate::model::hdr::SdrRenditionMode,
        ai: Option<crate::develop::AiSource>,
        scope: Option<ScopeFrame>,
    ) {
        self.preview.scope = match (self.core.document.full(), recipe, scope) {
            (Some(image), Some(recipe), Some(pixels)) => {
                Some(Frame::new(image, recipe.clone(), pixels, sdr_rendition, ai))
            }
            _ => None,
        };
    }
    /// Shows `out`, a whole-photo render of the open photo with `recipe`, in the
    /// histogram and the vectorscope, as a render's frame would: for tests and
    /// shots, which have no renderer.
    #[cfg(test)]
    pub(in crate::app) fn show_rendered(
        &mut self,
        out: &crate::rendered::Rendered,
        recipe: Recipe,
    ) {
        let image = self.core.document.full().expect("a decoded photo").clone();
        let ai = self.shown_ai_source_for(&image, &recipe);
        self.preview.histogram = out.histogram();
        let pixels = Arc::new(crate::develop::quality::reduced(
            out,
            crate::app::develop::vectorscope::EDGE,
        ));
        self.preview.scope = Some(Frame::new(
            &image,
            recipe,
            pixels,
            self.core.session.sdr_rendition,
            ai,
        ));
    }
    /// The mask whose selection the scope shows: the one it is pinned to, with
    /// any tool ([`Editor::scope_pin`](crate::app::Editor::scope_pin)), or else the Mask tool's selected one,
    /// unless Selected Mask Only is off. Not the one under the pointer, which
    /// would render again for every row and pin it passes. None while Before
    /// shows alone: its settings have masks of their own, which the index
    /// doesn't name.
    pub(in crate::app) fn scope_mask(&self) -> Option<usize> {
        use crate::app::develop::state::Tool;
        if self.view.compare.renders_before_alone() {
            return None;
        }
        if let Some(pinned) = self.scope_pin() {
            return Some(pinned);
        }
        let selected = self.selected_mask()?;
        (self.view.vectorscope.mask_only
            && self.view.is(Tool::Mask)
            && selected < self.core.document.edit.recipe().masks.len())
        .then_some(selected)
    }
    /// The reference photo's scope due while Reference View shows, drawn
    /// beside the edit's with Show Both Photos so a look can be matched by
    /// making them overlap, and read by its sample points: its key and decoded
    /// photo. `None` without Reference View, before the reference is developed,
    /// or while neither Show Both Photos nor a sample point on the reference
    /// needs it, so the reference isn't rendered for nothing. It carries the
    /// open document's AI source when the reference is the open photo, matching
    /// the Reference pane.
    pub(in crate::app) fn reference_scope_due(&self) -> Option<(Key, Arc<CameraImage>)> {
        if !self.reference_view() {
            return None;
        }
        let points = self.view.sample_points.reference(self.reference.photo);
        if !self.view.vectorscope.reference_trace && points.is_empty() {
            return None;
        }
        let side = self.reference_side()?;
        let ai = self.core.document.ai_source_for(&side.image, &side.recipe);
        let filters = self.core.extensions.filters.resolve(&side.recipe);
        Some((
            Key::new(&side.image, &side.recipe, ai.as_ref())
                .with_filters(filters)
                .with_sdr_rendition(self.core.session.sdr_rendition),
            side.image,
        ))
    }
    /// Shows or hides the vectorscope under the histogram. Shown, the photo renders
    /// again, as its frames carry the scope's copy only while it shows.
    pub(in crate::app) fn toggle_vectorscope(&mut self) {
        self.view.vectorscope.shown = !self.view.vectorscope.shown;
        if self.view.vectorscope.shown {
            self.schedule();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::masks::MaskShape;
    use eframe::egui;

    fn photo(ctx: &egui::Context) -> Arc<CameraImage> {
        crate::app::testing::editor_with_blue_photo(ctx, Default::default(), false).1
    }

    fn left_half_masked() -> Recipe {
        use crate::model::masks::{MaskComponent, MaskGroup};
        Recipe {
            masks: vec![MaskGroup {
                components: vec![MaskComponent::new(MaskShape::Linear {
                    from: [0.45, 0.5],
                    to: [0.55, 0.5],
                })],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Show Both Photos (the reference's trace) is kept in the session. A
    /// session saved without it, or from before the reference could be left out, when color was the
    /// unwritten default, doesn't show it; one that chose the reference in
    /// color or as the outline since removed does.
    #[test]
    fn the_scopes_choices_are_kept_in_the_session() {
        let chosen = VectorscopeView {
            reference_trace: true,
            ..Default::default()
        };
        let saved = serde_json::to_string(&view_to_session(chosen)).unwrap();
        assert!(!saved.contains("reference_outline"), "{saved}");
        let read: VectorscopeLayout = serde_json::from_str(&saved).unwrap();
        assert_eq!(view_from_session(&read), chosen);
        for old in [
            r#"{"shown":true,"reference_outline":true}"#,
            r#"{"shown":true,"reference_color":true}"#,
        ] {
            let old: VectorscopeLayout = serde_json::from_str(old).unwrap();
            assert!(view_from_session(&old).reference_trace);
        }
        let old: VectorscopeLayout = serde_json::from_str(r#"{"shown":true}"#).unwrap();
        let view = view_from_session(&old);
        assert!(!view.reference_trace);
        assert!(!VectorscopeView::default().reference_trace);
        let saved = view_to_session(view);
        assert!(!saved.reference_outline && !saved.reference_color);
        // So is Selected Mask Only, on unless turned off.
        assert!(view.mask_only, "on in a session saved before it existed");
        let whole = VectorscopeView {
            mask_only: false,
            ..Default::default()
        };
        let saved = serde_json::to_string(&view_to_session(whole)).unwrap();
        let read: VectorscopeLayout = serde_json::from_str(&saved).unwrap();
        assert_eq!(view_from_session(&read), whole);
        // The skin wedge is off unless turned on, and kept once it is.
        assert!(!view.skin_wedge, "off in a session that never chose it");
        assert!(!VectorscopeView::default().skin_wedge);
        let wedge = VectorscopeView {
            skin_wedge: true,
            ..Default::default()
        };
        let saved = serde_json::to_string(&view_to_session(wedge)).unwrap();
        let read: VectorscopeLayout = serde_json::from_str(&saved).unwrap();
        assert_eq!(view_from_session(&read), wedge);
    }

    #[test]
    fn the_scope_is_due_for_the_frame_shown() {
        let ctx = egui::Context::default();
        let (mut e, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        assert!(e.vectorscope_due().is_none(), "no frame yet");
        let pixels: ScopeFrame = Arc::new(crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        });
        let recipe = Recipe {
            exposure: 0.3,
            ..Default::default()
        };
        e.keep_scope_frame(
            Some(&recipe),
            crate::model::hdr::SdrRenditionMode::HdrOff,
            None,
            Some(pixels.clone()),
        );
        let (key, shown) = e.vectorscope_due().expect("the frame's scope");
        assert!(Arc::ptr_eq(&shown, &image));
        assert!(Arc::ptr_eq(key.frame().unwrap(), &pixels));
        assert_eq!(key.recipe(), &recipe);
        // Frame-backed keys keep the rendition mode that produced the frame (e.g.
        // `HdrOff` during a mask overlay), even when the session mode is `CameraRaw`.
        e.core.session.sdr_rendition = crate::model::hdr::SdrRenditionMode::CameraRaw;
        let (mask_key, _) = e
            .vectorscope_due()
            .expect("the frame's scope under CameraRaw");
        assert_eq!(
            mask_key, key,
            "frame-backed vectorscope key must keep the producing frame's rendition mode"
        );
        e.core.session.sdr_rendition = crate::model::hdr::SdrRenditionMode::HdrOff;
        // A whole render without one, as while the scope was hidden: none.
        e.keep_scope_frame(
            Some(&recipe),
            crate::model::hdr::SdrRenditionMode::HdrOff,
            None,
            None,
        );
        assert!(e.vectorscope_due().is_none());
        // A frame kept for a photo since replaced is not due for the next.
        e.keep_scope_frame(
            Some(&recipe),
            crate::model::hdr::SdrRenditionMode::HdrOff,
            None,
            Some(pixels),
        );
        e.core.document.set_image(photo(&ctx));
        assert!(e.vectorscope_due().is_none());
    }

    /// The scope follows the Mask tool's selected mask: not another tool's, not
    /// with Selected Mask Only off or Before shown alone, and not one that no
    /// longer exists; the key
    /// tells a mask's scope from the whole photo's.
    #[test]
    fn the_scope_follows_the_selected_mask() {
        use crate::app::develop::state::Tool;
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.core.document.edit.setup_mut().masks = left_half_masked().masks;
        let rendered = crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        };
        e.show_rendered(&rendered, left_half_masked());
        let due_mask = |e: &crate::app::Editor| e.vectorscope_due().unwrap().0.mask();
        assert_eq!(due_mask(&e), None, "no mask selected");
        e.view.set_tool(Tool::Mask);
        assert_eq!(due_mask(&e), None, "the Mask tool, no mask selected");
        e.select_mask(Some(0), None);
        assert_eq!(due_mask(&e), Some(0));
        e.view.vectorscope.mask_only = false;
        assert_eq!(due_mask(&e), None, "Selected Mask Only off");
        e.view.vectorscope.mask_only = true;
        e.select_mask(Some(3), None);
        assert_eq!(due_mask(&e), None, "no such mask");
        // One the edit has but the frame, rendered before it, doesn't yet.
        e.core
            .document
            .edit
            .setup_mut()
            .masks
            .push(Default::default());
        e.select_mask(Some(1), None);
        assert_eq!(due_mask(&e), None, "not in the frame's edit");
        e.select_mask(Some(0), None);
        assert_eq!(due_mask(&e), None, "the frame's masks aren't the edit's");
        e.core.document.edit.setup_mut().masks.pop();
        e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        assert_eq!(due_mask(&e), None, "Before, alone, has masks of its own");
        e.view.compare = Default::default();
        assert_eq!(due_mask(&e), Some(0));
        e.view.set_tool(Tool::None);
        assert_eq!(due_mask(&e), None, "another tool");
        let image = e.core.document.full().unwrap().clone();
        let r = Recipe::default();
        assert!(Key::new(&image, &r, None) != Key::new(&image, &r, None).of_mask(Some(0)));
    }

    /// After a mask is deleted, the pin's index names its new place. A frame
    /// rendered before the deletion still lists the masks as they were, so
    /// until a frame of the new list arrives the scope measured stays,
    /// rather than tracing the mask that used to be at that index.
    #[test]
    fn a_frame_of_another_mask_list_keeps_the_scope_measured() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        let mut before = left_half_masked();
        let mut right = before.masks[0].clone();
        right.invert = true;
        before.masks.push(right);
        e.core.document.edit.setup_mut().masks = before.masks.clone();
        let rendered = crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        };
        e.show_rendered(&rendered, before.clone());
        e.set_scope_pin(Some(1));
        let (pinned, image) = e.vectorscope_due().unwrap();
        assert_eq!(pinned.mask(), Some(1));
        e.core.vectorscope.shown(Some((pinned.clone(), image)));
        // The first mask goes, and the pin moves up with its own mask.
        e.core.document.edit.setup_mut().masks.remove(0);
        e.set_scope_pin(Some(0));
        let (due, _) = e.vectorscope_due().unwrap();
        assert!(due == pinned, "not the deleted mask: {due:?}");
        // A frame of the new list: its own index.
        let after = Recipe {
            masks: e.core.document.edit.recipe().masks.clone(),
            ..Default::default()
        };
        e.show_rendered(&rendered, after.clone());
        assert_eq!(e.vectorscope_due().unwrap().0.mask(), Some(0));
        let (pinned, image) = e.vectorscope_due().unwrap();
        e.core.vectorscope.shown(Some((pinned.clone(), image)));
        // Duplicated, the pin moves past the end of the frame's masks: the
        // scope measured still stays, rather than the whole photo's.
        e.core
            .document
            .edit
            .setup_mut()
            .masks
            .insert(0, after.masks[0].clone());
        e.set_scope_pin(Some(1));
        let (due, _) = e.vectorscope_due().unwrap();
        assert!(due == pinned, "not the whole photo: {due:?}");
        // With the Masks panel off, the frames have none, and the whole
        // photo's scope is due rather than one kept for good.
        e.show_rendered(&rendered, e.effective_recipe());
        e.core.document.edit.setup_mut().panels.set(
            crate::model::panels::Panel::Masks,
            crate::model::panels::PanelState::Off,
        );
        e.show_rendered(&rendered, e.effective_recipe());
        assert_eq!(e.vectorscope_due().unwrap().0.mask(), None);
        let _ = e.core.vectorscope.stop();
    }

    /// A pinned mask's scope stays due with any tool, and with Selected Mask
    /// Only off, until it is unpinned; Before alone still has masks of its own.
    #[test]
    fn a_pinned_masks_scope_stays_with_any_tool() {
        use crate::app::develop::state::Tool;
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        let mut masked = left_half_masked();
        masked.masks.push(masked.masks[0].clone());
        e.core.document.edit.setup_mut().masks = masked.masks.clone();
        let rendered = crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        };
        e.show_rendered(&rendered, masked);
        let due_mask = |e: &crate::app::Editor| e.vectorscope_due().unwrap().0.mask();
        e.view.set_tool(Tool::Mask);
        e.select_mask(Some(1), None);
        e.set_scope_pin(Some(1));
        e.view.set_tool(Tool::None);
        assert_eq!(due_mask(&e), Some(1), "the whole photo's controls");
        e.view.set_tool(Tool::Crop);
        assert_eq!(due_mask(&e), Some(1), "another tool");
        e.view.set_tool(Tool::Mask);
        e.select_mask(Some(0), None);
        assert_eq!(due_mask(&e), Some(1), "another mask selected");
        e.view.vectorscope.mask_only = false;
        assert_eq!(due_mask(&e), Some(1), "Selected Mask Only off");
        e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        assert_eq!(due_mask(&e), None, "Before, alone, has masks of its own");
        e.view.compare = Default::default();
        e.view.vectorscope.mask_only = true;
        e.set_scope_pin(None);
        assert_eq!(due_mask(&e), Some(0), "the selected mask again");
        e.view.set_tool(Tool::None);
        assert_eq!(due_mask(&e), None, "unpinned, another tool");
    }

    /// The reference's scope is due only while Reference View shows a developed reference,
    /// and is the reference's own photo and edit, not the edit being made.
    #[test]
    fn the_reference_scope_is_due_only_in_reference_view() {
        let ctx = egui::Context::default();
        let (mut e, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.view.vectorscope.reference_trace = true;
        assert!(e.reference_scope_due().is_none(), "no Reference View");
        let reference = photo(&ctx);
        let warm = Recipe {
            temperature: 4000.,
            ..Default::default()
        };
        e.show_reference(crate::catalog::PhotoId(3), reference.clone(), warm.clone());
        let (key, shown) = e.reference_scope_due().expect("in Reference View");
        assert!(Arc::ptr_eq(&shown, &reference) && !Arc::ptr_eq(&shown, &image));
        assert!(key == Key::new(&reference, &warm, None));
        // Back to the edit alone: none.
        e.toggle_reference_view();
        assert!(e.reference_scope_due().is_none());
    }

    /// In Reference View the reference is measured only for what reads it:
    /// Show Both Photos' trace, or a sample point placed on the reference.
    #[test]
    fn the_reference_is_measured_only_when_something_reads_it() {
        use crate::app::develop::sample_points::SamplePoints;
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        let id = crate::catalog::PhotoId(3);
        e.show_reference(id, photo(&ctx), Recipe::default());
        e.view.vectorscope.reference_trace = false;
        assert!(e.reference_scope_due().is_none(), "nothing reads it");
        e.view.sample_points = SamplePoints::placed(true, &[[0.5; 2]], None);
        assert!(
            e.reference_scope_due().is_none(),
            "a point on the edit only"
        );
        e.view.sample_points = SamplePoints::placed(false, &[], Some((id, &[[0.5; 2]])));
        assert!(e.reference_scope_due().is_none(), "points hidden");
        e.view.sample_points = SamplePoints::placed(true, &[], Some((id, &[[0.5; 2]])));
        assert!(
            e.reference_scope_due().is_some(),
            "a point on the reference"
        );
        e.view.sample_points = SamplePoints::default();
        e.view.vectorscope.reference_trace = true;
        assert!(e.reference_scope_due().is_some(), "Show Both Photos");
    }

    /// When Reference View shows the open document with AI Upscale ready,
    /// `reference_scope_due` carries the document's `AiSource::Upscale`,
    /// matching the Reference pane render.
    #[test]
    fn same_photo_reference_scope_carries_ai_upscale() {
        let ctx = egui::Context::default();
        let (mut e, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        let id = crate::catalog::PhotoId(7);
        e.core.document.catalog_photo = Some(id);
        let mut recipe = Recipe::default();
        recipe.switch_ai_upscale(true);
        e.core.document.edit.setup_mut().ai_upscale = recipe.ai_upscale;
        let mut up = (*image).clone();
        up.width *= 2;
        up.height *= 2;
        up.pixels = vec![[0.2, 0.2, 0.2]; (up.width * up.height) as usize].into();
        up.metadata = image.metadata.scaled_2x();
        up.recovered = Default::default();
        up.pixels.share();
        let _ = up.recovered.set(Arc::new(up.clone()));
        let ai = crate::develop::AiSource::upscale(Arc::new(up));
        e.core.document.ai_upscale.source = Some(ai.clone());
        e.show_reference(id, image.clone(), recipe.clone());
        e.view.vectorscope.reference_trace = true;
        let (key, shown) = e.reference_scope_due().expect("same-photo reference scope");
        assert!(Arc::ptr_eq(&shown, &image));
        assert_eq!(key, Key::new(&image, &recipe, Some(&ai)));
        assert_ne!(key, Key::new(&image, &recipe, None));
    }
}
