//! When an editor shows a reduced draft of an edit before its full render,
//! as RAWmakase's Develop does: while a view is being edited, a draft keeps
//! sliders responsive on a machine slower than they change, unless the
//! view's last full render was quick, when a draft would only add work and a
//! blurry frame. Opening a photo or changing the view goes straight to the
//! full render.
//!
//! Each view (the whole photo, a region at 100%) keeps its own [`Drafts`].
use std::time::Duration;

/// A full render finished within this turns drafts off for the view.
pub const QUICK: Duration = Duration::from_millis(40);

/// Once drafts are off for a view, they only turn back on after two warm
/// full renders of at least this duration (without an intervening [`QUICK`]
/// render), so a single OS scheduling blip does not flash a blurry draft
/// between sharp frames.
pub const SLOW: Duration = Duration::from_millis(80);

/// A whole-photo draft halves the render's long edge until it has at most
/// this many pixels.
const DRAFT_PIXELS: f32 = 1_000_000.;

/// What one view knows of its recent full renders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drafts {
    quick: bool,
    seen: bool,
    slow_streak: u8,
}

impl Drafts {
    /// Whether the next render of the view starts with a draft: only while
    /// `editing` it (the same photo in the same view as the last frame shown)
    /// and only when its recent full renders were not quick.
    pub fn wanted(&self, editing: bool) -> bool {
        editing && !self.quick
    }
    /// Records a warm full render of the view already being edited: it took
    /// `took`, and was `finished`, with nothing left to do before it shows. A
    /// frame read back from the GPU or still to be converted is not finished,
    /// so it never counts as quick.
    pub fn rendered(&mut self, took: Duration, finished: bool) {
        self.seen = true;
        if !finished {
            self.quick = false;
            self.slow_streak = 0;
            return;
        }
        if took < QUICK {
            self.quick = true;
            self.slow_streak = 0;
        } else if self.quick && took >= SLOW {
            self.slow_streak += 1;
            if self.slow_streak >= 2 {
                self.quick = false;
                self.slow_streak = 0;
            }
        }
    }
    /// Records a cold full render (opening a photo, zooming in, panning to a
    /// new region, or resizing Fit). Cold GPU renders include one-time upload
    /// and sampling work that does not repeat on slider drags, so a finished
    /// cold render never turns drafts on; if nothing has been measured yet, it
    /// starts optimistic and lets the first warm edit judge the GPU's steady
    /// speed. An unfinished (CPU) render still turns drafts on immediately.
    pub fn rendered_cold(&mut self, took: Duration, finished: bool) {
        if !finished {
            self.seen = true;
            self.quick = false;
            self.slow_streak = 0;
            return;
        }
        if took < QUICK || !self.seen {
            self.seen = true;
            self.quick = true;
            self.slow_streak = 0;
        } else {
            self.slow_streak = 0;
        }
    }
}

/// The long edge of a whole-photo draft of a `width` by `height` render (after
/// crop, as a render's long edge applies to it), or `None` when the render is
/// small enough already.
pub fn draft_edge(width: u32, height: u32) -> Option<u32> {
    let aspect = width.min(height) as f32 / width.max(height).max(1) as f32;
    let mut edge = width.max(height) as f32;
    let mut halved = 0;
    while edge * edge * aspect > DRAFT_PIXELS && halved < 4 {
        edge /= 2.;
        halved += 1;
    }
    (halved > 0).then_some(edge.round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_halves_the_edge_to_at_most_a_megapixel() {
        // A 3:2 photo's Fit on a large HiDPI view.
        assert_eq!(draft_edge(2360, 1573), Some(1180));
        assert_eq!(draft_edge(1200, 800), None);
        // Cropped square, the same long edge has more pixels.
        assert_eq!(draft_edge(1200, 1200), Some(600));
        // Four halvings at most.
        assert_eq!(draft_edge(20000, 13333), Some(1250));
    }

    #[test]
    fn a_draft_comes_first_while_editing_unless_the_last_render_was_quick() {
        let mut view = Drafts::default();
        assert!(!view.wanted(false), "a new photo or view: the full render");
        assert!(view.wanted(true));
        view.rendered(Duration::from_millis(10), true);
        assert!(!view.wanted(true));
        // A single slow blip or a moderately timed GPU render does not flash a draft.
        view.rendered(QUICK, true);
        assert!(!view.wanted(true));
        view.rendered(SLOW, true);
        assert!(!view.wanted(true));
        // A quick frame clears the slow streak.
        view.rendered(Duration::from_millis(20), true);
        view.rendered(SLOW, true);
        assert!(!view.wanted(true));
        // Two slow warm renders without a quick one turn drafts back on.
        view.rendered(SLOW, true);
        assert!(view.wanted(true));
        // Once drafts are on, only a render faster than QUICK turns them off again.
        view.rendered(Duration::from_millis(50), true);
        assert!(view.wanted(true));
        view.rendered(Duration::from_millis(10), true);
        assert!(!view.wanted(true));
        // Quick, but with finishing still to do: immediately turns drafts on.
        view.rendered(Duration::from_millis(10), false);
        assert!(view.wanted(true));
    }

    #[test]
    fn a_cold_gpu_render_does_not_force_drafts_on_warm_edits() {
        let mut view = Drafts::default();
        // First cold finished GPU render (upload + sample): optimistic until a warm edit.
        view.rendered_cold(Duration::from_millis(240), true);
        assert!(!view.wanted(true));
        // Subsequent cold pan/zoom keeps quick state intact.
        view.rendered_cold(Duration::from_millis(150), true);
        assert!(!view.wanted(true));
        // Two genuinely slow warm edits turn drafts on, and a later slow cold render keeps them on.
        view.rendered(SLOW, true);
        view.rendered(SLOW, true);
        assert!(view.wanted(true));
        view.rendered_cold(Duration::from_millis(150), true);
        assert!(view.wanted(true));
        // Unfinished (CPU) cold render turns drafts on immediately.
        let mut cpu = Drafts::default();
        cpu.rendered_cold(Duration::from_millis(10), false);
        assert!(cpu.wanted(true));
    }
}
