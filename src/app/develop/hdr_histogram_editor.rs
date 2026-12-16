//! [`Editor`] integration for [`super::hdr_histogram`].
use crate::app::Editor;
use crate::app::develop::hdr_histogram::{Key, Shown, Source};
use crate::camera_data::CameraImage;
use crate::rendered::HdrImage;
use std::sync::Arc;

impl Editor {
    /// The HDR histogram due for the edit shown, or why there is none.
    pub(in crate::app) fn hdr_histogram_due(
        &self,
    ) -> Result<(Key, Arc<CameraImage>), &'static str> {
        // Preview for SDR display shows the SDR rendition's histogram, as the photo.
        if self.view.sdr_preview {
            return Err(crate::app::develop::viewport::SDR_PREVIEW);
        }
        let image = self
            .core
            .document
            .full()
            .ok_or("the photo is still opening")?;
        let recipe = self.effective_recipe();
        crate::app::develop::viewport::hdr_master_refused(&recipe, image)?;
        let ai = self.shown_ai_source(image, &recipe.ai_denoise);
        let filters = self.core.extensions.filters.resolve(&recipe);
        Ok((
            Key::new(image, &recipe, ai.as_ref()).with_filters(filters),
            image.clone(),
        ))
    }
    /// What Develop's histogram shows, asking for the HDR histogram it is due.
    pub(in crate::app) fn histogram_source(&mut self) -> Source<'_> {
        let due = self.hdr_histogram_due();
        let (key, image) = match due {
            Ok(due) => due,
            Err(why) => {
                self.core.hdr_histogram.release();
                let hdr = self.effective_recipe().hdr.is_active();
                return Source::Sdr(hdr.then(|| why.to_owned()));
            }
        };
        self.core.hdr_histogram.request(key.clone(), image);
        match self.core.hdr_histogram.shown(&key) {
            Shown::Current(m) | Shown::Earlier(m) => Source::Hdr(m),
            Shown::Rendering => Source::Sdr(Some("the HDR histogram is rendering".into())),
            Shown::Failed(e) => Source::Sdr(Some(format!("the HDR histogram failed: {e}"))),
        }
    }
    /// The master measured for the edit as it is now, if there is one.
    pub(in crate::app) fn hdr_histogram_master(&self) -> Option<&HdrImage> {
        let (key, _) = self.hdr_histogram_due().ok()?;
        self.core.hdr_histogram.current(&key).map(|m| &m.master)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::develop::readout::Values;
    use crate::app::shell::display::HdrDisplay;
    use eframe::egui;

    /// An HDR edit's histogram is its master's on any display, keyed by the photo
    /// and the edit alone: a headroom change renders nothing. Where it shows no
    /// HDR preview, the readout reads that master; a refused master falls back to
    /// the SDR histogram with the reason.
    #[test]
    fn an_hdr_edit_has_an_hdr_histogram_on_any_display() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        assert_eq!(e.hdr_histogram_due().err(), Some("HDR is off"));
        assert!(matches!(e.histogram_source(), Source::Sdr(None)));
        e.core.document.edit.setup_mut().hdr.enabled = true;
        // The default display shows no HDR.
        let (key, _) = e
            .hdr_histogram_due()
            .expect("an HDR histogram on an SDR display");
        e.view.hdr_display = HdrDisplay {
            headroom: 4.,
            potential: 16.,
            float_surface: true,
            ..HdrDisplay::default()
        };
        assert_eq!(
            e.hdr_histogram_due().unwrap().0,
            key,
            "headroom isn't its key"
        );
        e.view.hdr_display = HdrDisplay::default();
        let start = std::time::Instant::now();
        loop {
            match e.histogram_source() {
                Source::Hdr(m) => {
                    assert!(m.histogram.total() > 0);
                    break;
                }
                Source::Sdr(why) => {
                    assert_eq!(why.as_deref(), Some("the HDR histogram is rendering"))
                }
            }
            assert!(start.elapsed().as_secs() < 20, "no HDR histogram");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // The readout reads the master, with no headroom on this display.
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::new(64., 48.));
        e.update_readout(Some(egui::Pos2::new(10., 10.)), rect, None);
        assert!(
            matches!(
                e.view.readout.values,
                Some(Values::Hdr { headroom, .. }) if headroom == 1.
            ),
            "{:?}",
            e.view.readout.values
        );
        // Refused in HDR: the SDR histogram, with why, and the master is dropped.
        e.core.document.edit.setup_mut().effects.clarity = 0.6;
        assert!(matches!(
            e.histogram_source(),
            Source::Sdr(Some(why)) if why == "this edit doesn't render in HDR yet"
        ));
        assert!(!e.core.hdr_histogram.has_measured());
        e.update_readout(Some(egui::Pos2::new(10., 10.)), rect, None);
        assert!(!matches!(e.view.readout.values, Some(Values::Hdr { .. })));
        let _ = e.core.hdr_histogram.stop();
    }
}
