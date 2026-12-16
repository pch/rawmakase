//! The stored Standard preview Develop shows while a photo opens (issue #213),
//! until its first live render. It is only something to look at: nothing that
//! reads the photo (samples, the readout, white balance picking, the histogram,
//! tools, Before/After, export) ever reads it.
//!
//! Workers read the preview cache off the UI thread, decode the JPEG and
//! convert it through the monitor profile: one for the photo being opened and
//! one for its neighbour, so preparing the neighbour never replaces or holds up
//! the photo's own read. The last two neighbours prepared are kept, so moving
//! on can show one in the first frame.
use crate::app::image_buffer::PackedRgba;
use crate::app::worker::latest::Latest;
use crate::catalog::PhotoId;
use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Previews};
use std::{collections::VecDeque, path::PathBuf};

/// Prepared neighbours kept.
const KEPT: usize = 2;

/// Which stored preview, for which photo, as which load asked for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub photo: PhotoId,
    pub path: PathBuf,
    pub identity: String,
    pub monitor: Option<PathBuf>,
}

struct Job {
    /// The load it is for; `None` for a neighbour prepared ahead.
    load: Option<u64>,
    wanted: Wanted,
}

/// A stored preview read, ready to upload.
#[derive(Clone)]
pub struct StandIn {
    pub load: Option<u64>,
    pub wanted: Wanted,
    pub image: PackedRgba,
}

pub struct StandIns {
    /// Reads the photo being opened.
    opening: Latest<Job>,
    /// Reads the neighbour, on its own thread so a read stalled on a network
    /// share never holds up the photo being opened.
    ahead: Latest<Job>,
    /// Neighbours prepared ahead, oldest first.
    prepared: VecDeque<StandIn>,
    /// The neighbour last asked for, so it is not asked for every time.
    asked: Option<Wanted>,
    /// The photo opened last and its preview identity then, to tell on leaving
    /// it whether its edit changed.
    opened: Option<(PhotoId, String)>,
    /// Whether the photo opened was checked for a new edit since Develop was
    /// last shown, so another module checks it once, not every frame.
    checked_away: bool,
}

/// A reader of stored previews, its cache opened on first use.
fn reader(
    on_ready: impl Fn(StandIn) + Send + 'static,
    wake: crate::app::shell::host::Wake,
    previews: Previews,
) -> Latest<Job> {
    let mut cache: Option<PreviewCache> = None;
    Latest::new(move |job: Job| {
        if cache.is_none() {
            cache = previews.open().ok();
        }
        let Some(image) = cache.as_ref().and_then(|c| {
            c.load_sized(
                &job.wanted.path,
                &job.wanted.identity,
                PreviewKind::Standard,
            )
            .ok()
            .flatten()
        }) else {
            return;
        };
        let size = [image.width(), image.height()];
        let mut rgb = image.into_raw();
        // As the renderer does: a failed transform shows the sRGB pixels.
        if let Some(monitor) = &job.wanted.monitor {
            let _ = crate::color_management::display_transform(monitor, &mut rgb);
        }
        let image = PackedRgba::from_rgb(size, &rgb);
        on_ready(StandIn {
            load: job.load,
            wanted: job.wanted,
            image,
        });
        wake();
    })
}

impl StandIns {
    pub fn new(
        on_ready: impl Fn(StandIn) + Send + Clone + 'static,
        wake: crate::app::shell::host::Wake,
        previews: Previews,
    ) -> Self {
        Self {
            opening: reader(on_ready.clone(), wake.clone(), previews.clone()),
            ahead: reader(on_ready, wake, previews),
            prepared: VecDeque::new(),
            asked: None,
            opened: None,
            checked_away: false,
        }
    }
    /// Stops both readers at exit; each ends after the read in hand.
    pub fn stop(&mut self) -> [crate::app::task::lifecycle::Stopping; 2] {
        [self.opening.stop(), self.ahead.stop()]
    }
    /// Records the photo opened and its stored preview identity.
    pub fn set_opened(&mut self, opened: Option<(PhotoId, String)>) {
        self.opened = opened;
    }
    pub fn opened(&self) -> Option<&(PhotoId, String)> {
        self.opened.as_ref()
    }
    /// Develop is shown: leaving it checks the photo opened again.
    pub fn in_develop(&mut self) {
        self.checked_away = false;
    }
    /// Out of Develop: true the first time since Develop was last shown.
    pub fn check_away(&mut self) -> bool {
        !std::mem::replace(&mut self.checked_away, true)
    }
    /// Whether the photo opened is still Develop's: Develop was the module
    /// last shown, and no other module has checked the photo since. Code
    /// that switches module before opening another photo (dropping a photo
    /// on the window) leaves it Develop's until a frame of the other module.
    pub fn held_by_develop(&self) -> bool {
        !self.checked_away
    }
    /// Takes a prepared preview for `wanted`, or submits an opening read for
    /// `load` when none is cached.
    pub fn take_or_request(&mut self, load: u64, wanted: Wanted) -> Option<StandIn> {
        if let Some(ready) = self.take_prepared(&wanted) {
            return Some(ready);
        }
        self.opening.submit(Job {
            load: Some(load),
            wanted,
        });
        None
    }
    /// Requests `next` on the neighbour reader unless it is already asked for
    /// or prepared.
    pub fn prepare_ahead(&mut self, next: Wanted) {
        let known =
            self.asked.as_ref() == Some(&next) || self.prepared.iter().any(|p| p.wanted == next);
        if !known {
            self.asked = Some(next.clone());
            self.ahead.submit(Job {
                load: None,
                wanted: next,
            });
        }
    }
    /// Stores a prepared neighbour preview, clearing `asked` when it matches.
    pub fn keep_ahead(&mut self, stand_in: StandIn) {
        if self.asked.as_ref() == Some(&stand_in.wanted) {
            self.asked = None;
        }
        self.prepared
            .retain(|p| p.wanted.photo != stand_in.wanted.photo);
        self.prepared.push_back(stand_in);
        while self.prepared.len() > KEPT {
            self.prepared.pop_front();
        }
    }
    /// A neighbour already prepared, taken out to be shown.
    fn take_prepared(&mut self, wanted: &Wanted) -> Option<StandIn> {
        let at = self.prepared.iter().position(|p| p.wanted == *wanted)?;
        self.prepared.remove(at)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn prepared_len(&self) -> usize {
        self.prepared.len()
    }
}
