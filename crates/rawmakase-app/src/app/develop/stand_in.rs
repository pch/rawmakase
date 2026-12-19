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
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
};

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
    /// Per-path invalidation generation captured when the read was submitted.
    path_gen: u64,
}

/// A stored preview read, ready to upload.
#[derive(Clone)]
pub struct StandIn {
    pub load: Option<u64>,
    pub wanted: Wanted,
    pub image: PackedRgba,
    pub(crate) path_gen: u64,
}
#[cfg(any(test, feature = "test-support"))]
impl StandIn {
    pub fn new(load: Option<u64>, wanted: Wanted, image: PackedRgba) -> Self {
        Self {
            load,
            wanted,
            image,
            path_gen: 0,
        }
    }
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
    /// Per-path invalidation generations bumped when a file is rewritten so
    /// prepared entries and late completions from pre-rewrite reads are dropped.
    path_generations: HashMap<PathBuf, u64>,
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
            c.load_sized_cached(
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
            path_gen: job.path_gen,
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
            path_generations: HashMap::new(),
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
    /// The photo opened is checked as left by Develop: true the first time
    /// since Develop was last shown, whether another module's frame or
    /// another photo opening checks it.
    pub fn check_away(&mut self) -> bool {
        !std::mem::replace(&mut self.checked_away, true)
    }
    fn path_gen(&self, path: &Path) -> u64 {
        self.path_generations.get(path).copied().unwrap_or(0)
    }
    /// Drops prepared or in-flight stand-ins for a rewritten `path` so Develop
    /// never shows a pre-rewrite Standard preview.
    pub(crate) fn forget_path(&mut self, path: &Path) {
        let entry = self.path_generations.entry(path.to_path_buf()).or_default();
        *entry = entry.wrapping_add(1);
        self.prepared.retain(|p| p.wanted.path != path);
        if self.asked.as_ref().is_some_and(|w| w.path == path) {
            self.asked = None;
        }
    }
    /// Whether `stand_in` was read after the latest rewrite invalidation for
    /// its file.
    fn is_current(&self, stand_in: &StandIn) -> bool {
        self.path_gen(&stand_in.wanted.path) == stand_in.path_gen
    }
    /// Handles a finished stand-in read: returns the image when it answers the
    /// active `load` and `photo` and is still current, or stores a current
    /// neighbour read-ahead (`load == None`) for the next step.
    pub fn receive(
        &mut self,
        stand_in: StandIn,
        load: u64,
        photo: Option<PhotoId>,
    ) -> Option<PackedRgba> {
        if !self.is_current(&stand_in) {
            return None;
        }
        match stand_in.load {
            Some(for_load) => {
                (for_load == load && photo == Some(stand_in.wanted.photo)).then_some(stand_in.image)
            }
            None => {
                self.keep_ahead(stand_in);
                None
            }
        }
    }
    /// Takes a prepared preview for `wanted`, or submits an opening read for
    /// `load` when none is cached.
    pub fn take_or_request(&mut self, load: u64, wanted: Wanted) -> Option<StandIn> {
        if let Some(ready) = self.take_prepared(&wanted) {
            return Some(ready);
        }
        let path_gen = self.path_gen(&wanted.path);
        self.opening.submit(Job {
            load: Some(load),
            wanted,
            path_gen,
        });
        None
    }
    /// Requests `next` on the neighbour reader unless it is already asked for
    /// or prepared.
    pub fn prepare_ahead(&mut self, next: Wanted) {
        let known =
            self.asked.as_ref() == Some(&next) || self.prepared.iter().any(|p| p.wanted == next);
        if !known {
            let path_gen = self.path_gen(&next.path);
            self.asked = Some(next.clone());
            self.ahead.submit(Job {
                load: None,
                wanted: next,
                path_gen,
            });
        }
    }
    /// Stores a prepared neighbour preview, clearing `asked` when it matches.
    fn keep_ahead(&mut self, stand_in: StandIn) {
        if !self.is_current(&stand_in) {
            return;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::preview_cache::Stamp;
    use std::time::Duration;

    #[test]
    fn stand_in_reads_cached_standard_preview_without_statting_original() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.ARW");
        std::fs::write(&path, b"original raw")?;
        let previews = Previews::new(dir.path().join("previews.sqlite3"));
        {
            let mut cache = previews.open()?;
            let im = image::RgbImage::from_pixel(32, 20, image::Rgb([100, 110, 120]));
            cache.store_sized(
                &path,
                "edit-id",
                PreviewKind::Standard,
                &Stamp::read(&path)?,
                2048,
                &im,
            )?;
        }
        // Rewrite the file on disk: StandIns should serve the cached Standard
        // preview without `stat`ting the original.
        std::fs::write(&path, b"rewritten raw with different size")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut stand_ins = StandIns::new(
            move |stand_in| {
                let _ = tx.send(stand_in);
            },
            crate::app::shell::host::noop_wake(),
            previews,
        );
        let wanted = Wanted {
            photo: PhotoId(1),
            path,
            identity: "edit-id".into(),
            monitor: None,
        };
        assert!(stand_ins.take_or_request(7, wanted.clone()).is_none());
        let ready = rx.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(ready.load, Some(7));
        assert_eq!(ready.wanted, wanted);
        assert_eq!(ready.image.into_parts().0, [32, 20]);
        let waited = crate::app::task::lifecycle::wait_for(
            stand_ins.stop().into_iter().collect(),
            Duration::from_secs(5),
        );
        assert_eq!(waited.detached, 0);
        Ok(())
    }

    #[test]
    fn forget_path_clears_prepared_and_rejects_stale_completions() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.ARW");
        std::fs::write(&path, b"original raw")?;
        let previews = Previews::new(dir.path().join("previews.sqlite3"));
        {
            let mut cache = previews.open()?;
            let im = image::RgbImage::from_pixel(16, 12, image::Rgb([10, 20, 30]));
            cache.store_sized(
                &path,
                "edit-id",
                PreviewKind::Standard,
                &Stamp::read(&path)?,
                2048,
                &im,
            )?;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let mut stand_ins = StandIns::new(
            move |stand_in| {
                let _ = tx.send(stand_in);
            },
            crate::app::shell::host::noop_wake(),
            previews,
        );
        let wanted = Wanted {
            photo: PhotoId(1),
            path: path.clone(),
            identity: "edit-id".into(),
            monitor: None,
        };
        stand_ins.prepare_ahead(wanted.clone());
        let pre_rewrite = rx.recv_timeout(Duration::from_secs(5))?;
        assert!(stand_ins.is_current(&pre_rewrite));
        // Forgetting the path invalidates the in-flight completion before it is
        // kept, and also clears any already-prepared entry.
        stand_ins.forget_path(&path);
        assert!(!stand_ins.is_current(&pre_rewrite));
        stand_ins.keep_ahead(pre_rewrite);
        assert_eq!(stand_ins.prepared_len(), 0);

        // A new read-ahead after `forget_path` is accepted and cleared again on
        // a second `forget_path`.
        stand_ins.prepare_ahead(wanted);
        let post_rewrite = rx.recv_timeout(Duration::from_secs(5))?;
        assert!(stand_ins.is_current(&post_rewrite));
        stand_ins.keep_ahead(post_rewrite);
        assert_eq!(stand_ins.prepared_len(), 1);
        stand_ins.forget_path(&path);
        assert_eq!(stand_ins.prepared_len(), 0);

        let waited = crate::app::task::lifecycle::wait_for(
            stand_ins.stop().into_iter().collect(),
            Duration::from_secs(5),
        );
        assert_eq!(waited.detached, 0);
        Ok(())
    }
}
