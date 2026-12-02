//! Develop's clipping warnings, as Lightroom's histogram triangles: shadows and
//! highlights are shown independently, hovering a triangle shows its warning
//! while the pointer stays there, and J turns both on or off. Alt-dragging a
//! tone slider shows Lightroom's threshold view instead. View state only,
//! never saved with the edit.
use crate::model::params::ParameterId;
pub(in crate::app) use crate::rendered::ClipSide;
use crate::rendered::{ClipOverlay, Histogram};
use eframe::egui::Color32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct ClippingView {
    /// Turned on by a triangle's click or by J.
    on: ClipOverlay,
    /// The triangle under the pointer, shown only while it stays there.
    hover: Option<ClipSide>,
    /// The threshold view of a tone slider held with Alt, shown only while it
    /// stays held.
    threshold: Option<ClipSide>,
}
/// The end of the range whose threshold view Alt-dragging `id` shows, as in
/// Lightroom: Exposure, Highlights and Whites the highlights; Shadows and Blacks
/// the shadows.
pub(in crate::app) fn threshold_side(id: ParameterId) -> Option<ClipSide> {
    match id {
        ParameterId::Exposure | ParameterId::Highlights | ParameterId::Whites => {
            Some(ClipSide::Highlights)
        }
        ParameterId::Shadows | ParameterId::Blacks => Some(ClipSide::Shadows),
        _ => None,
    }
}
impl ClippingView {
    pub(in crate::app) fn is_on(&self, side: ClipSide) -> bool {
        match side {
            ClipSide::Shadows => self.on.shadows,
            ClipSide::Highlights => self.on.highlights,
        }
    }
    /// Both warnings are on, as the toolbar's Clipping button shows.
    pub(in crate::app) fn both_on(&self) -> bool {
        self.on.shadows && self.on.highlights
    }
    /// A triangle's click.
    pub(in crate::app) fn toggle(&mut self, side: ClipSide) {
        let on = !self.is_on(side);
        match side {
            ClipSide::Shadows => self.on.shadows = on,
            ClipSide::Highlights => self.on.highlights = on,
        }
    }
    /// J: both on when either is off, otherwise both off, as in Lightroom.
    pub(in crate::app) fn toggle_both(&mut self) {
        let on = !self.both_on();
        self.on = ClipOverlay {
            shadows: on,
            highlights: on,
            threshold: None,
        };
    }
    pub(in crate::app) fn set_hover(&mut self, side: Option<ClipSide>) {
        self.hover = side;
    }
    /// Shows the threshold view of `side` this frame; a frame clears it.
    pub(in crate::app) fn set_threshold(&mut self, side: Option<ClipSide>) {
        self.threshold = side;
    }
    /// Off, as leaving Develop leaves it.
    pub(in crate::app) fn clear(&mut self) {
        *self = Self::default();
    }
    /// The edit's view: the warnings turned on and the hovered one, or the
    /// threshold view while a tone slider is held with Alt.
    pub(in crate::app) fn overlay(&self) -> ClipOverlay {
        ClipOverlay {
            threshold: self.threshold,
            ..self.warnings()
        }
    }
    /// The warnings alone, for the photos beside the edit: the threshold view
    /// is of the slider being moved, which moves only the edit.
    pub(in crate::app) fn warnings(&self) -> ClipOverlay {
        let hovered = |side| self.hover == Some(side);
        ClipOverlay {
            shadows: self.on.shadows || hovered(ClipSide::Shadows),
            highlights: self.on.highlights || hovered(ClipSide::Highlights),
            threshold: None,
        }
    }
}

/// A channel clips visibly when more than this share of the pixels does.
pub(in crate::app) const CLIPPED_SHARE: f32 = 0.001;

/// Which channels clip at `side`: red, green, blue.
pub(in crate::app) fn clipped_channels(histogram: &Histogram, side: ClipSide) -> [bool; 3] {
    let counts = match side {
        ClipSide::Shadows => histogram.clipped.shadows,
        ClipSide::Highlights => histogram.clipped.highlights,
    };
    clipped_share(counts, histogram.total())
}
/// Which channels of `total` pixels clip, `counts` clipping in each.
pub(in crate::app) fn clipped_share(counts: [u32; 3], total: u32) -> [bool; 3] {
    let total = total.max(1) as f32;
    counts.map(|n| n as f32 / total > CLIPPED_SHARE)
}
/// The triangle's color: the clipping channels mixed, white when all three
/// clip, as Lightroom's; `None` when none clips.
pub(in crate::app) fn indicator_color(channels: [bool; 3]) -> Option<Color32> {
    let [r, g, b] = channels.map(|on| if on { 235 } else { 60 });
    channels.contains(&true).then(|| Color32::from_rgb(r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_and_highlight_warnings_toggle_independently() {
        let mut view = ClippingView::default();
        view.toggle(ClipSide::Shadows);
        assert_eq!(
            view.overlay(),
            ClipOverlay {
                shadows: true,
                ..ClipOverlay::NONE
            }
        );
        view.toggle(ClipSide::Highlights);
        view.toggle(ClipSide::Shadows);
        assert_eq!(
            view.overlay(),
            ClipOverlay {
                highlights: true,
                ..ClipOverlay::NONE
            }
        );
    }

    #[test]
    fn j_turns_both_on_when_either_is_off_and_both_off_otherwise() {
        let mut view = ClippingView::default();
        view.toggle_both();
        assert!(view.both_on());
        view.toggle_both();
        assert_eq!(view.overlay(), ClipOverlay::NONE);
        // One on: J turns the other on too, not this one off.
        view.toggle(ClipSide::Highlights);
        view.toggle_both();
        assert!(view.both_on());
    }

    #[test]
    fn hovering_a_triangle_shows_its_warning_only_while_hovered() {
        let mut view = ClippingView::default();
        view.set_hover(Some(ClipSide::Highlights));
        assert_eq!(
            view.overlay(),
            ClipOverlay {
                highlights: true,
                ..ClipOverlay::NONE
            }
        );
        assert!(!view.is_on(ClipSide::Highlights));
        view.set_hover(None);
        assert_eq!(view.overlay(), ClipOverlay::NONE);
        // Hovering a warning that is on changes nothing, and leaving keeps it on.
        view.toggle(ClipSide::Shadows);
        view.set_hover(Some(ClipSide::Shadows));
        view.set_hover(None);
        assert!(view.overlay().shadows);
    }

    #[test]
    fn a_held_threshold_view_replaces_the_warnings_on_the_edit_alone() {
        let mut view = ClippingView::default();
        view.toggle(ClipSide::Shadows);
        view.set_threshold(Some(ClipSide::Highlights));
        assert_eq!(
            view.overlay(),
            ClipOverlay {
                shadows: true,
                ..ClipOverlay::threshold(ClipSide::Highlights)
            }
        );
        assert_eq!(view.warnings().threshold, None);
        assert!(view.warnings().shadows);
        // Letting go keeps the warnings turned on.
        view.set_threshold(None);
        assert_eq!(view.overlay(), view.warnings());
        assert!(view.overlay().shadows);
    }

    #[test]
    fn exposure_highlights_and_whites_show_the_highlights_shadows_and_blacks_the_shadows() {
        use ParameterId::*;
        for id in [Exposure, Highlights, Whites] {
            assert_eq!(threshold_side(id), Some(ClipSide::Highlights), "{id:?}");
        }
        for id in [Shadows, Blacks] {
            assert_eq!(threshold_side(id), Some(ClipSide::Shadows), "{id:?}");
        }
        for id in [Contrast, Texture, Temperature] {
            assert_eq!(threshold_side(id), None, "{id:?}");
        }
    }

    #[test]
    fn triangles_light_from_the_working_space_counts_not_the_end_bins() {
        let mut h = Histogram::EMPTY;
        h.bins[1][128] = 10_000;
        // Many pixels in the top bin that do not reach the threshold, e.g. 0.998,
        // light nothing.
        h.bins[0][255] = 5_000;
        assert_eq!(clipped_channels(&h, ClipSide::Highlights), [false; 3]);
        h.clipped.highlights = [50, 50, 0];
        h.clipped.shadows = [0, 0, 5];
        assert_eq!(
            clipped_channels(&h, ClipSide::Highlights),
            [true, true, false]
        );
        // 5 of 10,000 is under the visible share.
        assert_eq!(clipped_channels(&h, ClipSide::Shadows), [false; 3]);
        assert_eq!(indicator_color([false; 3]), None);
        assert_eq!(
            indicator_color([true, true, false]),
            Some(Color32::from_rgb(235, 235, 60))
        );
        assert_eq!(
            indicator_color([true; 3]),
            Some(Color32::from_rgb(235, 235, 235))
        );
    }
}

#[cfg(test)]
#[path = "clipping_editor_tests.rs"]
mod editor_tests;
