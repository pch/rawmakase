//! A film scanner's infrared scan of the frame, kept beside the colour image. The
//! film's dyes are nearly transparent to infrared, while dust, hairs and scratches
//! block it, so the plane is a map of the film's defects (docs/retouching.md).
//!
//! The plane is never part of the colour or the alpha: it rides beside
//! [`CameraImage::pixels`](super::CameraImage) in its own slot, shared by clones, and
//! what the engine derives from it is kept with the image it was derived from.
use std::any::Any;
use std::sync::{Arc, Mutex};

/// An infrared scan: 16-bit samples, 0 for no infrared through the film, row by row
/// over the decoded image's grid (turned upright as its colour image is). The
/// decoder builds it only where the plane covers the colour image sample for sample;
/// immutable after.
pub struct InfraredPlane {
    width: u32,
    height: u32,
    samples: Arc<[u16]>,
}

impl std::fmt::Debug for InfraredPlane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "InfraredPlane({} × {})", self.width, self.height)
    }
}

impl InfraredPlane {
    /// `samples` over `width` × `height` pixels; `None` when they don't fill it
    /// exactly or the plane is empty.
    pub fn new(width: u32, height: u32, samples: Vec<u16>) -> Option<Self> {
        let count = (width as usize).checked_mul(height as usize)?;
        (count > 0 && samples.len() == count).then(|| Self {
            width,
            height,
            samples: samples.into(),
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    /// The samples, row by row.
    pub fn samples(&self) -> &[u16] {
        &self.samples
    }
}

/// Where a decoded image keeps its infrared plane, and what the engine derived from
/// it for this image (its dust analysis and healed copies). A clone shares the plane
/// and starts with nothing derived: a copy of an image is another image, and an
/// image derived from this one never holds it through its own slot.
#[derive(Default)]
pub struct InfraredSlot {
    plane: Option<Arc<InfraredPlane>>,
    derived: Mutex<Option<Arc<dyn Any + Send + Sync>>>,
    film_dust_derived: Mutex<Option<Arc<dyn Any + Send + Sync>>>,
}

impl Clone for InfraredSlot {
    fn clone(&self) -> Self {
        Self {
            plane: self.plane.clone(),
            derived: Mutex::default(),
            film_dust_derived: Mutex::default(),
        }
    }
}

impl InfraredSlot {
    pub fn new(plane: Arc<InfraredPlane>) -> Self {
        Self {
            plane: Some(plane),
            derived: Mutex::default(),
            film_dust_derived: Mutex::default(),
        }
    }
    pub fn plane(&self) -> Option<&Arc<InfraredPlane>> {
        self.plane.as_ref()
    }
    /// The engine's state derived from the plane for this image, locked: the
    /// engine owns its type and what it keeps there, and waits on the lock while
    /// another render derives it.
    pub fn derived(&self) -> std::sync::MutexGuard<'_, Option<Arc<dyn Any + Send + Sync>>> {
        self.derived.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The derived state when no one is deriving it now; `None` while it is locked.
    pub fn try_derived(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        self.derived.try_lock().ok()?.clone()
    }
    /// The engine's cached AI film dust healing state for this image, locked.
    pub fn film_dust_derived(
        &self,
    ) -> std::sync::MutexGuard<'_, Option<Arc<dyn Any + Send + Sync>>> {
        self.film_dust_derived
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
    /// The cached AI film dust healing state when unlocked.
    pub fn try_film_dust_derived(&self) -> Option<Arc<dyn Any + Send + Sync>> {
        self.film_dust_derived.try_lock().ok()?.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plane_must_fill_its_size() {
        assert!(InfraredPlane::new(2, 2, vec![0; 4]).is_some());
        assert!(InfraredPlane::new(2, 2, vec![0; 3]).is_none());
        assert!(InfraredPlane::new(0, 0, vec![]).is_none());
    }

    /// A clone shares the plane and nothing derived from the original.
    #[test]
    fn a_clone_shares_the_plane_and_not_what_was_derived() {
        let plane = Arc::new(InfraredPlane::new(1, 1, vec![7]).unwrap());
        let slot = InfraredSlot::new(plane.clone());
        *slot.derived() = Some(Arc::new(3u8));
        let copy = slot.clone();
        assert!(Arc::ptr_eq(copy.plane().unwrap(), &plane));
        assert!(copy.try_derived().is_none());
        assert!(slot.try_derived().is_some());
    }
}
