//! Thin `egui-wgpu` presentation adapter bridging UI-agnostic core preview types
//! ([`crate::develop::gpu::TextureLease`] and [`crate::app::develop::hdr_preview::CpuHdrFrame`])
//! to `egui::TextureId`s.
//!
//! Responsibilities:
//! - Maps pooled GPU [`TextureLease`]s (keyed by their globally unique slot ID) to
//!   native `egui::TextureId`s via [`egui_wgpu::RenderState`], one for each
//!   [`egui::TextureFilter`] a slot is drawn with, reusing the existing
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
use std::sync::{Arc, Mutex};

/// A GPU-presented texture lease registered with `egui-wgpu` for display.
///
/// Cloning is cheap (`Arc` bump). When the compute worker runs on a decoupled
/// Metal device/command queue, dropping the last clone queues the underlying
/// [`TextureLease`] for between-frame retirement on [`Presentation`], which
/// attaches it to `egui`'s command queue via `on_submitted_work_done` after
/// `eframe` has submitted any frame that may have painted it. That guarantees
/// the worker's `TargetPool` never overwrites a texture while `egui` is still
/// sampling it, even when a `PresentedLease` is dropped mid-`draw()`.
#[derive(Clone)]
pub(in crate::app) struct PresentedLease {
    pub id: egui::TextureId,
    pub size: [usize; 2],
    _hold: Arc<HeldLease>,
}

struct HeldLease {
    lease: Option<TextureLease>,
    retired: Option<Arc<Mutex<Vec<TextureLease>>>>,
}

impl Drop for HeldLease {
    fn drop(&mut self) {
        if let (Some(lease), Some(retired)) = (self.lease.take(), self.retired.take()) {
            retired
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(lease);
        }
    }
}

/// Operations on a native texture registry (production: [`egui_wgpu::RenderState`],
/// tests: a deterministic in-memory fake).
trait TextureRegistry {
    type Handle;
    type Upload;

    fn register_lease(
        &mut self,
        lease: &Self::Handle,
        filter: egui::TextureFilter,
    ) -> Option<egui::TextureId>;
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
    /// Keyed by slot ID and filter: a native registration fixes its sampler, and
    /// a pooled slot drawn smoothly in one pane can come back to one drawn as
    /// hard pixels, such as the magnifier's.
    leases: HashMap<(u64, egui::TextureFilter), RegisteredLease<W>>,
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
        filter: egui::TextureFilter,
        handle: &R::Handle,
        make_weak: impl FnOnce() -> W,
    ) -> Option<egui::TextureId> {
        if let Some(entry) = self.leases.get_mut(&(slot_id, filter)) {
            entry.generation = generation;
            return Some(entry.id);
        }
        let id = registry.register_lease(handle, filter)?;
        self.leases.insert(
            (slot_id, filter),
            RegisteredLease {
                weak: make_weak(),
                id,
                generation,
            },
        );
        Some(id)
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

/// Imports a 2D Metal texture created on a separate `wgpu::Device` (opened from the
/// same `MTLDevice`) into `dst_device` without copying any pixels.
#[cfg(target_os = "macos")]
fn import_metal_texture(dst_device: &wgpu::Device, src: &wgpu::Texture) -> Option<wgpu::Texture> {
    use objc2::Message as _;
    use objc2_metal::{MTLResource as _, MTLTextureType};
    use wgpu::hal::api::Metal;

    let size = src.size();
    if src.dimension() != wgpu::TextureDimension::D2
        || size.depth_or_array_layers != 1
        || src.mip_level_count() != 1
        || src.sample_count() != 1
        || !src.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
    {
        return None;
    }

    // SAFETY: Both handles are live `wgpu` Metal objects for the duration of this
    // block. We verify both `wgpu::Device`s wrap the exact same `MTLDevice` before
    // retaining an extra ARC reference to the underlying `MTLTexture`.
    let raw = unsafe {
        let dst_hal = dst_device.as_hal::<Metal>()?;
        let dst_mtl_ptr: *const std::ffi::c_void =
            objc2::rc::Retained::as_ptr(dst_hal.raw_device()).cast();
        let src_hal = src.as_hal::<Metal>()?;
        let mtl_tex = src_hal.raw_handle();
        let src_dev = mtl_tex.device();
        let src_mtl_ptr: *const std::ffi::c_void = objc2::rc::Retained::as_ptr(&src_dev).cast();
        if src_mtl_ptr != dst_mtl_ptr {
            return None;
        }
        mtl_tex.retain()
    };
    let format = src.format();
    let copy_size = wgpu::hal::CopyExtent {
        width: size.width,
        height: size.height,
        depth: size.depth_or_array_layers,
    };
    // SAFETY: `raw` is a retained 2D `MTLTexture` on `dst_device`'s `MTLDevice`
    // created with `TEXTURE_BINDING` (`MTLTextureUsageShaderRead`). The producer
    // (`Processor::present*`) waits for GPU completion before issuing the
    // `TextureLease`, and `HeldLease` keeps the slot pinned until `dst_device`'s
    // queue finishes every command buffer that sampled it.
    let hal_tex = unsafe {
        wgpu::hal::metal::Device::texture_from_raw(
            raw,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            copy_size,
            None,
        )
    };
    let desc = wgpu::TextureDescriptor {
        label: Some("Imported Metal preview"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    // SAFETY: `hal_tex` matches `desc` and has already been written and synchronized
    // on the producer queue before import.
    Some(unsafe {
        dst_device.create_texture_from_hal::<Metal>(hal_tex, &desc, wgpu::TextureUses::RESOURCE)
    })
}

struct WgpuRegistry<'a> {
    state: &'a egui_wgpu::RenderState,
    decoupled_device: bool,
}

impl TextureRegistry for WgpuRegistry<'_> {
    type Handle = TextureLease;
    type Upload = wgpu::Texture;

    fn register_lease(
        &mut self,
        lease: &TextureLease,
        filter: egui::TextureFilter,
    ) -> Option<egui::TextureId> {
        let view = if self.decoupled_device {
            #[cfg(target_os = "macos")]
            {
                let imported = import_metal_texture(&self.state.device, lease.texture())?;
                imported.create_view(&Default::default())
            }
            #[cfg(not(target_os = "macos"))]
            {
                return None;
            }
        } else {
            lease.texture().create_view(&Default::default())
        };
        let filter = match filter {
            egui::TextureFilter::Nearest => wgpu::FilterMode::Nearest,
            egui::TextureFilter::Linear => wgpu::FilterMode::Linear,
        };
        Some(
            self.state
                .renderer
                .write()
                .register_native_texture(&self.state.device, &view, filter),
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
        let texture = self.state.device.create_texture(&wgpu::TextureDescriptor {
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
        self.state.queue.write_texture(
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
        let mut renderer = self.state.renderer.write();
        let id = match existing {
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(
                    &self.state.device,
                    &view,
                    wgpu::FilterMode::Linear,
                    id,
                );
                id
            }
            None => renderer.register_native_texture(
                &self.state.device,
                &view,
                wgpu::FilterMode::Linear,
            ),
        };
        Some((id, texture))
    }

    fn free(&mut self, id: egui::TextureId) {
        self.state.renderer.write().free_texture(&id);
    }
}

/// `egui-wgpu` presentation adapter owned by [`crate::app::Editor`].
#[derive(Default)]
pub(in crate::app) struct Presentation {
    render_state: Option<egui_wgpu::RenderState>,
    /// True when the preview render worker uses a separate compute `wgpu::Device`
    /// on the same Metal adapter rather than sharing `render_state.device`.
    decoupled_device: bool,
    /// Cross-device leases dropped during a frame, held until `flush_retired`
    /// runs between frames (after `eframe` submits the frame that may have
    /// painted them) and hands them to `state.queue.on_submitted_work_done`.
    retired: Arc<Mutex<Vec<TextureLease>>>,
    cache: Cache<WeakTextureId, wgpu::Texture>,
}

impl Presentation {
    pub(in crate::app) fn new(
        render_state: Option<egui_wgpu::RenderState>,
        decoupled_device: bool,
    ) -> Self {
        Self {
            render_state,
            decoupled_device,
            retired: Arc::new(Mutex::new(Vec::new())),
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

    /// Registers `lease` with `egui_wgpu`, sampled smoothly (or reuses its
    /// existing registration when the same pooled slot was rewritten at a newer
    /// generation) and returns a [`PresentedLease`] that keeps the backing pooled
    /// texture alive and synchronized for as long as the caller displays it.
    pub(in crate::app) fn present_lease(&mut self, lease: TextureLease) -> Option<PresentedLease> {
        self.present_lease_filtered(lease, egui::TextureFilter::Linear)
    }

    /// [`Self::present_lease`], sampled with `filter`.
    pub(in crate::app) fn present_lease_filtered(
        &mut self,
        lease: TextureLease,
        filter: egui::TextureFilter,
    ) -> Option<PresentedLease> {
        let state = self.render_state.as_ref()?;
        let mut registry = WgpuRegistry {
            state,
            decoupled_device: self.decoupled_device,
        };
        let id = self.cache.present_lease(
            &mut registry,
            lease.id(),
            lease.generation(),
            filter,
            &lease,
            || lease.weak_id(),
        )?;
        let [w, h] = lease.size();
        let retired = self.decoupled_device.then(|| Arc::clone(&self.retired));
        Some(PresentedLease {
            id,
            size: [w as usize, h as usize],
            _hold: Arc::new(HeldLease {
                lease: Some(lease),
                retired,
            }),
        })
    }

    /// Retires cross-device leases dropped since the previous flush once
    /// `egui`'s command queue finishes every already-submitted frame, polls the
    /// UI device non-blockingly so completed retirement callbacks fire even
    /// while the window is occluded or minimized, and unregisters any dead
    /// `egui_wgpu` texture registrations.
    ///
    /// Must only be called between frames (from `Editor::logic()` or at the
    /// start of `Editor::ui()` before `draw()`), never mid-`draw()`, so any
    /// lease dropped after being painted in the current frame stays pinned
    /// until `eframe` has submitted that frame.
    pub(in crate::app) fn flush_retired(&mut self) {
        if self.decoupled_device {
            let retired = {
                let mut guard = self.retired.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *guard)
            };
            if let Some(state) = self.render_state.as_ref() {
                if !retired.is_empty() {
                    state.queue.on_submitted_work_done(move || drop(retired));
                }
                let _ = state.device.poll(wgpu::PollType::Poll);
            }
        }
        self.gc_leases();
    }

    fn gc_leases(&mut self) {
        let Some(state) = self.render_state.as_ref() else {
            self.cache.leases.clear();
            return;
        };
        let mut registry = WgpuRegistry {
            state,
            decoupled_device: self.decoupled_device,
        };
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
        let mut registry = WgpuRegistry {
            state,
            decoupled_device: self.decoupled_device,
        };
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
        let mut registry = WgpuRegistry {
            state,
            decoupled_device: self.decoupled_device,
        };
        self.cache.sweep_hdr(&mut registry, |slot| {
            hdr_preview.current_frame(slot).map(|f| f.id)
        });
    }

    fn clear_registered(&mut self) {
        let retired = {
            let mut guard = self.retired.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        if let Some(state) = self.render_state.as_ref() {
            if self.decoupled_device && !retired.is_empty() {
                state.queue.on_submitted_work_done(move || drop(retired));
                let _ = state.device.poll(wgpu::PollType::Poll);
            }
            let mut registry = WgpuRegistry {
                state,
                decoupled_device: self.decoupled_device,
            };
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
        filters: HashMap<egui::TextureId, egui::TextureFilter>,
        upload_calls: usize,
        update_calls: usize,
        freed: Vec<egui::TextureId>,
    }

    impl TextureRegistry for FakeRegistry {
        type Handle = u64;
        type Upload = u64;

        fn register_lease(
            &mut self,
            _lease: &u64,
            filter: egui::TextureFilter,
        ) -> Option<egui::TextureId> {
            self.next_id += 1;
            self.register_calls += 1;
            let id = egui::TextureId::User(self.next_id);
            self.live.insert(id);
            self.filters.insert(id, filter);
            Some(id)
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

    const LINEAR: egui::TextureFilter = egui::TextureFilter::Linear;
    const NEAREST: egui::TextureFilter = egui::TextureFilter::Nearest;

    /// A pooled slot drawn smoothly and then as hard pixels gets a registration
    /// for each, each reused at its own filter, and both freed once it dies.
    #[test]
    fn lease_cache_registers_a_slot_once_per_filter() {
        let mut reg = FakeRegistry::default();
        let mut cache: Cache<Weak<()>, u64> = Cache::default();
        let slot = Arc::new(());
        let smooth = cache
            .present_lease(&mut reg, 1, 10, LINEAR, &1, || Arc::downgrade(&slot))
            .unwrap();
        let hard = cache
            .present_lease(&mut reg, 1, 11, NEAREST, &1, || Arc::downgrade(&slot))
            .unwrap();
        assert_ne!(smooth, hard);
        assert_eq!(reg.filters[&smooth], LINEAR);
        assert_eq!(reg.filters[&hard], NEAREST);
        assert_eq!(
            cache.present_lease(&mut reg, 1, 12, LINEAR, &1, || Arc::downgrade(&slot)),
            Some(smooth)
        );
        assert_eq!(
            cache.present_lease(&mut reg, 1, 12, NEAREST, &1, || Arc::downgrade(&slot)),
            Some(hard)
        );
        assert_eq!(reg.register_calls, 2);
        drop(slot);
        cache.gc_leases(&mut reg, |w| w.strong_count() > 0);
        assert!(reg.live.is_empty());
        assert!(cache.leases.is_empty());
    }

    #[test]
    fn lease_cache_reuses_registration_pins_live_and_gcs_only_dead_slots() {
        let mut reg = FakeRegistry::default();
        let mut cache: Cache<Weak<()>, u64> = Cache::default();

        // Simulate pool owning slot 1 and lending a lease to the UI.
        let pool_slot_1 = Arc::new(());
        let ui_lease_1 = Arc::clone(&pool_slot_1);
        let id1 = cache
            .present_lease(&mut reg, 1, 10, LINEAR, &1, || Arc::downgrade(&pool_slot_1))
            .unwrap();
        assert_eq!(reg.register_calls, 1);
        assert!(reg.live.contains(&id1));

        // Pool keeps slot 1 alive, UI drops its lease, pool reuses slot 1 at gen 11:
        // registration stays alive across GC and reuses the exact same TextureId.
        drop(ui_lease_1);
        cache.gc_leases(&mut reg, |w| w.strong_count() > 0);
        assert!(reg.freed.is_empty(), "slot still alive in pool");
        let ui_lease_1b = Arc::clone(&pool_slot_1);
        let id1_reused = cache
            .present_lease(&mut reg, 1, 11, LINEAR, &1, || Arc::downgrade(&pool_slot_1))
            .unwrap();
        assert_eq!(id1_reused, id1);
        assert_eq!(reg.register_calls, 1, "reused existing native registration");
        assert_eq!(cache.leases[&(1, LINEAR)].generation, 11);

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

    /// On macOS Metal, a texture written on a dedicated compute `wgpu::Device`
    /// opened from the same `wgpu::Adapter` imports zero-copy into the UI's
    /// `wgpu::Device` with identical pixels (for both SDR `Rgba8Unorm` and HDR
    /// `Rgba16Float`), and dropping the imported texture leaves the source valid.
    #[cfg(target_os = "macos")]
    #[test]
    fn metal_cross_device_texture_import_shares_pixels_zero_copy() {
        fn block_on_ready<F: std::future::Future>(fut: F) -> F::Output {
            let mut fut = std::pin::pin!(fut);
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            match fut.as_mut().poll(&mut cx) {
                std::task::Poll::Ready(v) => v,
                std::task::Poll::Pending => panic!("Metal adapter enumeration is synchronous"),
            }
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let Some(adapter) = block_on_ready(instance.enumerate_adapters(wgpu::Backends::METAL))
            .into_iter()
            .find(|a| a.get_info().backend == wgpu::Backend::Metal)
        else {
            return;
        };
        let (compute_device, compute_queue) =
            crate::develop::gpu::request_compute_device(&adapter, "Test compute device").unwrap();
        let (ui_device, ui_queue) =
            crate::develop::gpu::request_compute_device(&adapter, "Test UI device").unwrap();

        let size = wgpu::Extent3d {
            width: 64,
            height: 4,
            depth_or_array_layers: 1,
        };
        let src = compute_device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Compute preview"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let expected: Vec<u8> = (0..(64 * 4 * 4))
            .map(|i| ((i * 37 + 13) % 251) as u8)
            .collect();
        compute_queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &src,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &expected,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64 * 4),
                rows_per_image: Some(4),
            },
            size,
        );
        let sub = compute_queue.submit([]);
        compute_device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(sub),
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .unwrap();

        let imported = import_metal_texture(&ui_device, &src)
            .expect("same Metal adapter must import zero-copy");
        // Verify ui_device actually reads the exact pixels written by compute_device
        // through a compute shader sampling `imported` via `textureLoad`.
        let ui_view = imported.create_view(&Default::default());
        let ui_shader = ui_device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Read imported Metal texture"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
                @group(0) @binding(0) var src_tex: texture_2d<f32>;
                @group(0) @binding(1) var<storage, read_write> dst: array<u32>;
                @compute @workgroup_size(8, 4, 1)
                fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
                    let dims = textureDimensions(src_tex);
                    if (gid.x >= dims.x || gid.y >= dims.y) { return; }
                    let px = textureLoad(src_tex, vec2<u32>(gid.xy), 0);
                    let r = u32(round(clamp(px.r, 0.0, 1.0) * 255.0));
                    let g = u32(round(clamp(px.g, 0.0, 1.0) * 255.0));
                    let b = u32(round(clamp(px.b, 0.0, 1.0) * 255.0));
                    let a = u32(round(clamp(px.a, 0.0, 1.0) * 255.0));
                    dst[gid.y * dims.x + gid.x] = r | (g << 8u) | (b << 16u) | (a << 24u);
                }
                "#
                .into(),
            ),
        });
        let ui_pipeline = ui_device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Read imported Metal texture pipeline"),
            layout: None,
            module: &ui_shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let ui_out = ui_device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("UI sampled pixels"),
            size: expected.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let ui_readback = ui_device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("UI readback"),
            size: expected.len() as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let ui_bg = ui_device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UI sample imported bind group"),
            layout: &ui_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&ui_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: ui_out.as_entire_binding(),
                },
            ],
        });
        let mut ui_enc = ui_device.create_command_encoder(&Default::default());
        {
            let mut pass = ui_enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&ui_pipeline);
            pass.set_bind_group(0, &ui_bg, &[]);
            pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(4), 1);
        }
        ui_enc.copy_buffer_to_buffer(&ui_out, 0, &ui_readback, 0, expected.len() as u64);
        let ui_sub = ui_queue.submit([ui_enc.finish()]);
        let (ui_tx, ui_rx) = std::sync::mpsc::channel();
        ui_readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = ui_tx.send(r);
            });
        ui_device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(ui_sub),
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .unwrap();
        ui_rx.recv().unwrap().unwrap();
        assert_eq!(
            &*ui_readback.slice(..).get_mapped_range().unwrap(),
            expected.as_slice(),
            "ui_device must sample the exact pixels written on compute_device without copying"
        );
        ui_readback.unmap();
        drop(ui_bg);
        drop(ui_view);
        drop(imported);
        let _ = ui_device.poll(wgpu::PollType::Poll);

        // A texture without TEXTURE_BINDING must be rejected cleanly before HAL wrapping.
        let non_sampled = compute_device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Non-sampled storage texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        assert!(
            import_metal_texture(&ui_device, &non_sampled).is_none(),
            "textures without TEXTURE_BINDING must not be wrapped for sampling"
        );

        // Source texture must remain valid after dropping the imported alias.
        let readback = compute_device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Verify source"),
            size: expected.len() as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = compute_device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &src,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(64 * 4),
                    rows_per_image: Some(4),
                },
            },
            size,
        );
        let sub = compute_queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        compute_device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(sub),
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .unwrap();
        rx.recv().unwrap().unwrap();
        assert_eq!(
            &*readback.slice(..).get_mapped_range().unwrap(),
            expected.as_slice()
        );
        readback.unmap();

        // Also test HDR Rgba16Float texture import with initialized half-float
        // pixels, verified by sampling on ui_device + deferred retirement callback.
        let hdr_src = compute_device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Compute HDR preview"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        const HDR_SAMPLES: [(f32, u16); 9] = [
            (0.0, 0x0000),
            (0.25, 0x3400),
            (0.5, 0x3800),
            (0.75, 0x3A00),
            (1.0, 0x3C00),
            (1.5, 0x3E00),
            (2.0, 0x4000),
            (3.0, 0x4200),
            (4.0, 0x4400),
        ];
        let hdr_expected_f32: Vec<f32> = (0..(64 * 4 * 4))
            .map(|i| HDR_SAMPLES[i % HDR_SAMPLES.len()].0)
            .collect();
        let hdr_bytes: Vec<u8> = (0..(64 * 4 * 4))
            .flat_map(|i| HDR_SAMPLES[i % HDR_SAMPLES.len()].1.to_ne_bytes())
            .collect();
        compute_queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &hdr_src,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &hdr_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(64 * 8),
                rows_per_image: Some(4),
            },
            size,
        );
        let hdr_write_sub = compute_queue.submit([]);
        compute_device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(hdr_write_sub),
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .unwrap();
        let hdr_imported = import_metal_texture(&ui_device, &hdr_src)
            .expect("Rgba16Float HDR texture must import zero-copy");
        let hdr_view = hdr_imported.create_view(&Default::default());
        let hdr_shader = ui_device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Read imported HDR Metal texture"),
            source: wgpu::ShaderSource::Wgsl(
                r#"
                @group(0) @binding(0) var src_tex: texture_2d<f32>;
                @group(0) @binding(1) var<storage, read_write> dst: array<vec4<f32>>;
                @compute @workgroup_size(8, 4, 1)
                fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
                    let dims = textureDimensions(src_tex);
                    if (gid.x >= dims.x || gid.y >= dims.y) { return; }
                    dst[gid.y * dims.x + gid.x] = textureLoad(src_tex, vec2<u32>(gid.xy), 0);
                }
                "#
                .into(),
            ),
        });
        let hdr_pipeline = ui_device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Read imported HDR Metal texture pipeline"),
            layout: None,
            module: &hdr_shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let hdr_out_size = (hdr_expected_f32.len() * 4) as u64;
        let hdr_out = ui_device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("UI HDR sampled pixels"),
            size: hdr_out_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let hdr_readback = ui_device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("UI HDR readback"),
            size: hdr_out_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let hdr_bg = ui_device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UI sample imported HDR bind group"),
            layout: &hdr_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&hdr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: hdr_out.as_entire_binding(),
                },
            ],
        });
        let mut hdr_enc = ui_device.create_command_encoder(&Default::default());
        {
            let mut pass = hdr_enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&hdr_pipeline);
            pass.set_bind_group(0, &hdr_bg, &[]);
            pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(4), 1);
        }
        hdr_enc.copy_buffer_to_buffer(&hdr_out, 0, &hdr_readback, 0, hdr_out_size);
        let retired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let retired_flag = Arc::clone(&retired);
        let ui_sub = ui_queue.submit([hdr_enc.finish()]);
        ui_queue.on_submitted_work_done(move || {
            retired_flag.store(true, std::sync::atomic::Ordering::Release);
        });
        let (hdr_tx, hdr_rx) = std::sync::mpsc::channel();
        hdr_readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = hdr_tx.send(r);
            });
        ui_device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(ui_sub),
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .unwrap();
        hdr_rx.recv().unwrap().unwrap();
        let got_hdr: Vec<f32> = hdr_readback
            .slice(..)
            .get_mapped_range()
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| f32::from_ne_bytes(c))
            .collect();
        assert_eq!(
            got_hdr, hdr_expected_f32,
            "ui_device must sample the exact half-float HDR pixels written on compute_device"
        );
        hdr_readback.unmap();
        assert!(retired.load(std::sync::atomic::Ordering::Acquire));
    }
}
