//! Thin `egui-wgpu` presentation adapter bridging UI-agnostic core preview types
//! ([`crate::develop::gpu::TextureLease`] and [`crate::app::develop::hdr_preview::CpuHdrFrame`])
//! to `egui::TextureId`s.
//!
//! Responsibilities:
//! - Maps pooled GPU [`TextureLease`]s (keyed by their globally unique slot ID) to
//!   native `egui::TextureId`s via [`egui_wgpu::RenderState`], reusing the existing
//!   registration whenever the presenter reuses a pooled slot at a newer generation,
//!   and garbage-collecting registrations once their [`WeakTextureId`] dies (both
//!   pool and all external leases dropped).
//! - Uploads CPU-rendered [`CpuHdrFrame`]s per HDR [`Slot`] (tracking `frame.id` so
//!   unchanged frames never re-upload) into `Rgba16Float` textures and frees them
//!   when slots drop or on teardown.
use crate::app::develop::hdr_preview::{CpuHdrFrame, HdrPreview, Slot};
use crate::develop::gpu::{TextureLease, WeakTextureId};
use eframe::{egui, egui_wgpu};
use std::collections::HashMap;
use std::sync::Arc;

/// Operations on a native texture registry (production: [`egui_wgpu::RenderState`],
/// tests: a deterministic in-memory fake).
trait TextureRegistry {
    type Handle;
    type Upload;

    fn register_lease(&mut self, lease: &Self::Handle) -> egui::TextureId;
    fn upload_hdr(
        &mut self,
        frame: &CpuHdrFrame,
        existing: Option<egui::TextureId>,
    ) -> Option<(egui::TextureId, Self::Upload)>;
    fn free(&mut self, id: egui::TextureId);
}

struct RegisteredLease<W> {
    weak: W,
    id: egui::TextureId,
    generation: u64,
}

struct UploadedHdrSlot<U> {
    frame_id: u64,
    id: egui::TextureId,
    /// Keeps the uploaded GPU texture alive while registered.
    _backing: U,
}

/// Core registration & GC tables, parameterized only internally so deterministic
/// unit tests can verify every lifecycle transition without a GPU window.
struct Cache<W, U> {
    leases: HashMap<u64, RegisteredLease<W>>,
    hdr_slots: [Option<UploadedHdrSlot<U>>; Slot::COUNT],
}

impl<W, U> Default for Cache<W, U> {
    fn default() -> Self {
        Self {
            leases: HashMap::new(),
            hdr_slots: std::array::from_fn(|_| None),
        }
    }
}

impl<W, U> Cache<W, U> {
    fn present_lease<R: TextureRegistry<Upload = U>>(
        &mut self,
        registry: &mut R,
        slot_id: u64,
        generation: u64,
        handle: &R::Handle,
        make_weak: impl FnOnce() -> W,
    ) -> egui::TextureId {
        if let Some(entry) = self.leases.get_mut(&slot_id) {
            entry.generation = generation;
            return entry.id;
        }
        let id = registry.register_lease(handle);
        self.leases.insert(
            slot_id,
            RegisteredLease {
                weak: make_weak(),
                id,
                generation,
            },
        );
        id
    }

    fn gc_leases<R: TextureRegistry<Upload = U>>(
        &mut self,
        registry: &mut R,
        is_alive: impl Fn(&W) -> bool,
    ) {
        let mut dead = Vec::new();
        self.leases.retain(|_, entry| {
            if is_alive(&entry.weak) {
                true
            } else {
                dead.push(entry.id);
                false
            }
        });
        for id in dead {
            registry.free(id);
        }
    }

    fn hdr_texture<R: TextureRegistry<Upload = U>>(
        &mut self,
        registry: &mut R,
        slot: Slot,
        frame: &CpuHdrFrame,
    ) -> Option<egui::TextureId> {
        let idx = slot.index();
        if let Some(existing) = &self.hdr_slots[idx]
            && existing.frame_id == frame.id
        {
            return Some(existing.id);
        }
        let existing_id = self.hdr_slots[idx].as_ref().map(|s| s.id);
        let (id, backing) = registry.upload_hdr(frame, existing_id)?;
        self.hdr_slots[idx] = Some(UploadedHdrSlot {
            frame_id: frame.id,
            id,
            _backing: backing,
        });
        Some(id)
    }

    fn sweep_hdr<R: TextureRegistry<Upload = U>>(
        &mut self,
        registry: &mut R,
        active_frame_id: impl Fn(Slot) -> Option<u64>,
    ) {
        for slot in Slot::ALL {
            if active_frame_id(slot).is_none()
                && let Some(old) = self.hdr_slots[slot.index()].take()
            {
                registry.free(old.id);
            }
        }
    }

    fn clear<R: TextureRegistry<Upload = U>>(&mut self, registry: &mut R) {
        for (_, entry) in self.leases.drain() {
            registry.free(entry.id);
        }
        for slot in &mut self.hdr_slots {
            if let Some(old) = slot.take() {
                registry.free(old.id);
            }
        }
    }
}

struct WgpuRegistry<'a>(&'a egui_wgpu::RenderState);

impl TextureRegistry for WgpuRegistry<'_> {
    type Handle = TextureLease;
    type Upload = wgpu::Texture;

    fn register_lease(&mut self, lease: &TextureLease) -> egui::TextureId {
        let view = lease.texture().create_view(&Default::default());
        self.0.renderer.write().register_native_texture(
            &self.0.device,
            &view,
            wgpu::FilterMode::Linear,
        )
    }

    fn upload_hdr(
        &mut self,
        frame: &CpuHdrFrame,
        existing: Option<egui::TextureId>,
    ) -> Option<(egui::TextureId, wgpu::Texture)> {
        let expected_len = (frame.width as usize)
            .checked_mul(frame.height as usize)?
            .checked_mul(4)?;
        if frame.width == 0 || frame.height == 0 || frame.rgba16f.len() != expected_len {
            return None;
        }
        let size = wgpu::Extent3d {
            width: frame.width,
            height: frame.height,
            depth_or_array_layers: 1,
        };
        let texture = self.0.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(if frame.is_overlay {
                "HDR overlay"
            } else {
                "HDR preview"
            }),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bytes: Vec<u8> = frame.rgba16f.iter().flat_map(|v| v.to_ne_bytes()).collect();
        self.0.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.width * 8),
                rows_per_image: Some(frame.height),
            },
            size,
        );
        let view = texture.create_view(&Default::default());
        let mut renderer = self.0.renderer.write();
        let id = match existing {
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(
                    &self.0.device,
                    &view,
                    wgpu::FilterMode::Linear,
                    id,
                );
                id
            }
            None => {
                renderer.register_native_texture(&self.0.device, &view, wgpu::FilterMode::Linear)
            }
        };
        Some((id, texture))
    }

    fn free(&mut self, id: egui::TextureId) {
        self.0.renderer.write().free_texture(&id);
    }
}

/// `egui-wgpu` presentation adapter owned by [`crate::app::Editor`].
#[derive(Default)]
pub(in crate::app) struct Presentation {
    render_state: Option<egui_wgpu::RenderState>,
    cache: Cache<WeakTextureId, wgpu::Texture>,
}

impl Presentation {
    pub(in crate::app) fn new(render_state: Option<egui_wgpu::RenderState>) -> Self {
        Self {
            render_state,
            cache: Cache::default(),
        }
    }

    /// Updates the attached `egui_wgpu::RenderState`. If a different renderer
    /// replaces the previous one, frees all textures registered on the old one.
    pub(in crate::app) fn set_render_state(&mut self, next: Option<&egui_wgpu::RenderState>) {
        match (&self.render_state, next) {
            (Some(cur), Some(next)) if Arc::ptr_eq(&cur.renderer, &next.renderer) => {}
            (None, None) => {}
            _ => {
                self.clear_registered();
                self.render_state = next.cloned();
            }
        }
    }

    pub(in crate::app) fn render_state(&self) -> Option<&egui_wgpu::RenderState> {
        self.render_state.as_ref()
    }

    pub(in crate::app) fn has_render_state(&self) -> bool {
        self.render_state.is_some()
    }

    /// Registers `lease` with `egui_wgpu` (or reuses its existing registration
    /// when the same pooled slot was rewritten at a newer generation) and returns
    /// its `(TextureId, [width, height])`.
    ///
    /// Callers must keep `lease` alive for as long as the returned `TextureId` is
    /// displayed so the engine's presenter never overwrites the backing texture.
    pub(in crate::app) fn present_lease(
        &mut self,
        lease: &TextureLease,
    ) -> Option<(egui::TextureId, [usize; 2])> {
        let state = self.render_state.as_ref()?;
        let mut registry = WgpuRegistry(state);
        let id =
            self.cache
                .present_lease(&mut registry, lease.id(), lease.generation(), lease, || {
                    lease.weak_id()
                });
        let [w, h] = lease.size();
        Some((id, [w as usize, h as usize]))
    }

    /// Unregisters GPU lease textures whose pooled slot and every external
    /// [`TextureLease`] have been dropped.
    ///
    /// Call at the start of a frame before `draw()` so textures drawn in the
    /// previous frame have already been submitted to `egui_wgpu` and textures
    /// drawn in the upcoming frame remain registered for the whole frame.
    pub(in crate::app) fn gc_leases(&mut self) {
        let Some(state) = self.render_state.as_ref() else {
            self.cache.leases.clear();
            return;
        };
        let mut registry = WgpuRegistry(state);
        self.cache.gc_leases(&mut registry, WeakTextureId::is_alive);
    }

    /// Ensures `frame` is uploaded for `slot` (no-op when `frame.id` matches what
    /// is already uploaded) and returns its `egui::TextureId`.
    pub(in crate::app) fn hdr_texture(
        &mut self,
        slot: Slot,
        frame: &Arc<CpuHdrFrame>,
    ) -> Option<egui::TextureId> {
        let state = self.render_state.as_ref()?;
        let mut registry = WgpuRegistry(state);
        self.cache.hdr_texture(&mut registry, slot, frame)
    }

    /// Frees uploaded CPU-HDR textures for any [`Slot`] that `hdr_preview` no
    /// longer holds (typically called right after [`HdrPreview::sync_slots`]).
    pub(in crate::app) fn sweep_hdr(&mut self, hdr_preview: &HdrPreview) {
        let Some(state) = self.render_state.as_ref() else {
            for slot in &mut self.cache.hdr_slots {
                *slot = None;
            }
            return;
        };
        let mut registry = WgpuRegistry(state);
        self.cache.sweep_hdr(&mut registry, |slot| {
            hdr_preview.current_frame(slot).map(|f| f.id)
        });
    }

    fn clear_registered(&mut self) {
        if let Some(state) = self.render_state.as_ref() {
            let mut registry = WgpuRegistry(state);
            self.cache.clear(&mut registry);
        } else {
            self.cache.leases.clear();
            for slot in &mut self.cache.hdr_slots {
                *slot = None;
            }
        }
    }
}

impl Drop for Presentation {
    fn drop(&mut self) {
        self.clear_registered();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Weak;

    #[derive(Default)]
    struct FakeRegistry {
        next_id: u64,
        live: HashSet<egui::TextureId>,
        register_calls: usize,
        upload_calls: usize,
        update_calls: usize,
        freed: Vec<egui::TextureId>,
    }

    impl TextureRegistry for FakeRegistry {
        type Handle = u64;
        type Upload = u64;

        fn register_lease(&mut self, _lease: &u64) -> egui::TextureId {
            self.next_id += 1;
            self.register_calls += 1;
            let id = egui::TextureId::User(self.next_id);
            self.live.insert(id);
            id
        }

        fn upload_hdr(
            &mut self,
            frame: &CpuHdrFrame,
            existing: Option<egui::TextureId>,
        ) -> Option<(egui::TextureId, u64)> {
            if frame.width == 0 || frame.height == 0 {
                return None;
            }
            self.upload_calls += 1;
            let id = match existing {
                Some(id) => {
                    self.update_calls += 1;
                    id
                }
                None => {
                    self.next_id += 1;
                    let id = egui::TextureId::User(self.next_id);
                    self.live.insert(id);
                    id
                }
            };
            Some((id, frame.id))
        }

        fn free(&mut self, id: egui::TextureId) {
            assert!(
                self.live.remove(&id),
                "double-free or unknown texture {id:?}"
            );
            self.freed.push(id);
        }
    }

    fn fake_frame(id: u64, width: u32, height: u32, is_overlay: bool) -> CpuHdrFrame {
        CpuHdrFrame {
            id,
            width,
            height,
            rgba16f: vec![0; (width * height * 4) as usize],
            is_overlay,
        }
    }

    #[test]
    fn lease_cache_reuses_registration_pins_live_and_gcs_only_dead_slots() {
        let mut reg = FakeRegistry::default();
        let mut cache: Cache<Weak<()>, u64> = Cache::default();

        // Simulate pool owning slot 1 and lending a lease to the UI.
        let pool_slot_1 = Arc::new(());
        let ui_lease_1 = Arc::clone(&pool_slot_1);
        let id1 = cache.present_lease(&mut reg, 1, 10, &1, || Arc::downgrade(&pool_slot_1));
        assert_eq!(reg.register_calls, 1);
        assert!(reg.live.contains(&id1));

        // Pool keeps slot 1 alive, UI drops its lease, pool reuses slot 1 at gen 11:
        // registration stays alive across GC and reuses the exact same TextureId.
        drop(ui_lease_1);
        cache.gc_leases(&mut reg, |w| w.strong_count() > 0);
        assert!(reg.freed.is_empty(), "slot still alive in pool");
        let ui_lease_1b = Arc::clone(&pool_slot_1);
        let id1_reused = cache.present_lease(&mut reg, 1, 11, &1, || Arc::downgrade(&pool_slot_1));
        assert_eq!(id1_reused, id1);
        assert_eq!(reg.register_calls, 1, "reused existing native registration");
        assert_eq!(cache.leases[&1].generation, 11);

        // Pool evicts slot 1 (e.g. window resized or renderer panicked), but the UI
        // still displays ui_lease_1b: GC MUST keep id1 registered.
        drop(pool_slot_1);
        cache.gc_leases(&mut reg, |w| w.strong_count() > 0);
        assert!(reg.freed.is_empty(), "UI lease keeps registration alive");
        assert!(reg.live.contains(&id1));

        // Once the UI replaces or clears its displayed Picture, ui_lease_1b drops:
        // GC frees id1 cleanly and removes it from the cache.
        drop(ui_lease_1b);
        cache.gc_leases(&mut reg, |w| w.strong_count() > 0);
        assert_eq!(reg.freed, vec![id1]);
        assert!(reg.live.is_empty());
        assert!(cache.leases.is_empty());
    }

    #[test]
    fn hdr_upload_cache_deduplicates_by_frame_id_updates_in_place_and_frees_on_sweep() {
        let mut reg = FakeRegistry::default();
        let mut cache: Cache<Weak<()>, u64> = Cache::default();

        let f1 = fake_frame(1, 4, 4, false);
        let id1 = cache.hdr_texture(&mut reg, Slot::Whole, &f1).unwrap();
        assert_eq!(reg.upload_calls, 1);
        assert_eq!(reg.update_calls, 0);

        // Same frame.id does not re-upload.
        let id1_again = cache.hdr_texture(&mut reg, Slot::Whole, &f1).unwrap();
        assert_eq!(id1_again, id1);
        assert_eq!(reg.upload_calls, 1);

        // New frame.id updates the existing slot texture in place.
        let f2 = fake_frame(2, 6, 4, false);
        let id2 = cache.hdr_texture(&mut reg, Slot::Whole, &f2).unwrap();
        assert_eq!(id2, id1);
        assert_eq!(reg.upload_calls, 2);
        assert_eq!(reg.update_calls, 1);

        // Separate overlay slot gets its own TextureId.
        let ov = fake_frame(3, 4, 4, true);
        let ov_id = cache
            .hdr_texture(&mut reg, Slot::OverlayRegion, &ov)
            .unwrap();
        assert_ne!(ov_id, id1);

        // Sweep where Slot::Whole stays active and Slot::OverlayRegion was dropped:
        // frees only OverlayRegion's texture.
        cache.sweep_hdr(&mut reg, |slot| (slot == Slot::Whole).then_some(2));
        assert_eq!(reg.freed, vec![ov_id]);
        assert!(reg.live.contains(&id1));

        // Teardown clears all remaining textures without double-free.
        cache.clear(&mut reg);
        assert!(reg.live.is_empty());
        assert_eq!(reg.freed, vec![ov_id, id1]);
    }
}
