//! Pure-Rust stateful Develop editor session for `rawmakase-wasm`.
//!
//! Decodes RAW and rendered photos into a bounded preview proxy (default
//! 1600px long edge) so 40–60 MP RAWs stay safely within 32-bit WebAssembly
//! linear memory, exposes RAWmakase Color/Standard and all 20 MIT-licensed
//! Fuji-ish film looks + built-in XMP presets, parses Lightroom `.xmp` presets
//! with 0–200% Amount scaling and graceful profile fallback reporting, tracks
//! Undo/Redo history, renders RGBA8 + 256-bin RGB/Luma histograms, and exports
//! client-side JPEGs.
use crate::params::{ParamsPatch, ParamsState, apply_patch};
use anyhow::{Context, Result, anyhow, ensure};
use image::{
    ImageEncoder,
    codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder},
};
use rawmakase_cancel::Cancel;
use rawmakase_decode::photo::{LensProfiles, Opened, open_bytes};
use rawmakase_engine::develop::{self, Measures, PreviewRenderer, quality};
use rawmakase_interop::{
    presets::{self, amount::PresetAmount, builtin},
    xmp,
};
use rawmakase_model::{
    camera_data::{CameraImage, Decode, Metadata},
    camera_profiles::{CameraProfile, ProfileLibrary, film_looks, open as builtin_profiles},
    lens::lensfun::installed::Handle as LensfunHandle,
    model::recipe::{Recipe, is_monochrome},
    rendered::{ClipOverlay, Judged, Rendered, unit_to_u8},
};
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;

/// Default preview proxy long edge (px) to bound memory for 40–60 MP RAWs.
pub const DEFAULT_MAX_PREVIEW_EDGE: u32 = 1600;
/// Long edge (px) of the tiny cached thumbnail proxy used for cheap look previews.
const LOOK_THUMB_BASE_EDGE: u32 = 160;
/// Maximum raw input file size (150 MiB) accepted in 32-bit WASM linear memory.
pub const MAX_INPUT_BYTES: usize = 150 * 1024 * 1024;
/// Maximum sensor pixel count decoded at full resolution during on-demand export
/// in 32-bit WASM linear memory; larger sensors fall back to half-size decode.
const FULL_EXPORT_MAX_PIXELS: u64 = 36_000_000;
/// Matches desktop Develop's `CLIPPED_SHARE`: a channel clips visibly when more
/// than 0.1% of the photo's pixels clip.
const CLIPPED_SHARE: f32 = 0.001;
const MAX_HISTORY_STEPS: usize = 80;

/// Options controlling optional histogram computation and clipping overlays during preview render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderOptions {
    /// Compute 256-bin Melissa RGB + Rec. 709 luma histograms.
    /// Set to `false` during live interactive drags to skip extra GPU/CPU work.
    pub include_histogram: bool,
    /// Paint highlight clipping warning (red) over pixels clipped in Melissa RGB.
    pub clip_highlights: bool,
    /// Paint shadow clipping warning (blue) over pixels clipped in Melissa RGB.
    pub clip_shadows: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            include_histogram: true,
            clip_highlights: false,
            clip_shadows: false,
        }
    }
}

impl RenderOptions {
    /// Converts the clipping flags into [`ClipOverlay`].
    pub fn clip_overlay(self) -> ClipOverlay {
        ClipOverlay {
            highlights: self.clip_highlights,
            shadows: self.clip_shadows,
        }
    }
}

/// Entry in the catalog of looks/profiles exposed to the browser UI.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LookEntry {
    pub id: String,
    pub name: String,
    pub group: String,
    pub monochrome: bool,
    pub supports_amount: bool,
}

/// Entry in the catalog of built-in XMP presets shipped with RAWmakase.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltinPresetEntry {
    pub id: String,
    pub name: String,
    pub group: String,
}

/// Full look and preset catalog returned by `list_looks()`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LookCatalog {
    pub looks: Vec<LookEntry>,
    pub builtin_presets: Vec<BuiltinPresetEntry>,
}

/// Active applied XMP preset metadata (for PixelPeeper `?preset=` or dropped `.xmp`).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivePresetSummary {
    pub name: String,
    pub amount: f32,
    pub supports_amount: bool,
    pub skipped: Vec<String>,
    pub profile_fallback: Option<String>,
}

/// Photo metadata returned by `open_photo()`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhotoOpened {
    pub filename: String,
    pub is_raw: bool,
    pub width: u32,
    pub height: u32,
    pub original_width: u32,
    pub original_height: u32,
    pub camera_make: String,
    pub camera_model: String,
    pub lens_model: String,
    pub iso: f32,
    pub shutter: f32,
    pub aperture: f32,
    pub focal_length: f32,
    pub as_shot_temp: f32,
    pub as_shot_tint: f32,
    pub profiles: Vec<LookEntry>,
    pub state: EditState,
}

/// Current editable state snapshot returned after mutations (look/preset/params/undo/redo/reset).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditState {
    pub active_look_id: String,
    pub active_look_name: String,
    pub look_amount: f32,
    pub look_supports_amount: bool,
    pub active_preset: Option<ActivePresetSummary>,
    pub params: ParamsState,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Result returned when applying an XMP or built-in preset.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetApplied {
    pub name: String,
    pub skipped: Vec<String>,
    pub profile_fallback: Option<String>,
    pub amount: f32,
    pub supports_amount: bool,
    pub state: EditState,
}

/// 256-bin histogram for the live sidebar display: Melissa RGB for `r`/`g`/`b`
/// (matching desktop Develop and the WebGPU backend) and Rec. 709 luma of the
/// displayed sRGB RGBA8 frame for `luma`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistogramBins {
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    pub luma: Vec<u32>,
    pub clipped_highlights: bool,
    pub clipped_shadows: bool,
}

/// Rendered preview output ready to paint on an HTML5 canvas.
#[derive(Clone, Debug)]
pub struct RenderedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub histogram: HistogramBins,
    pub engine: &'static str,
    pub render_ms: f64,
    pub warnings: Vec<String>,
}

#[derive(Clone)]
struct ActivePresetState {
    name: String,
    amount: f32,
    scaler: Option<PresetAmount>,
    skipped: Vec<String>,
    profile_fallback: Option<String>,
}

impl ActivePresetState {
    fn summary(&self) -> ActivePresetSummary {
        ActivePresetSummary {
            name: self.name.clone(),
            amount: self.amount,
            supports_amount: self.scaler.is_some(),
            skipped: self.skipped.clone(),
            profile_fallback: self.profile_fallback.clone(),
        }
    }
}

#[derive(Clone)]
struct HistorySnapshot {
    recipe: Recipe,
    active_preset: Option<ActivePresetState>,
}

struct OpenPhoto {
    image: CameraImage,
    thumbnail_image: CameraImage,
    profiles: Vec<Arc<CameraProfile>>,
    base_recipe: Recipe,
    recipe: Recipe,
    active_preset: Option<ActivePresetState>,
    pending_gesture: Option<HistorySnapshot>,
    undo_stack: Vec<HistorySnapshot>,
    redo_stack: Vec<HistorySnapshot>,
}

/// Stateful browser photo editing session.
pub struct Session {
    photo: Option<OpenPhoto>,
    cpu_renderer: PreviewRenderer,
    builtin_presets: Vec<xmp::Preset>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// Creates an empty session with built-in RAWmakase presets loaded.
    pub fn new() -> Self {
        let (builtin_presets, _) = builtin::presets();
        Self {
            photo: None,
            cpu_renderer: PreviewRenderer::default(),
            builtin_presets,
        }
    }

    /// Lists all base profiles, all 20 MIT-licensed Fuji-ish film looks, and
    /// all built-in RAWmakase presets.
    pub fn list_looks(&self) -> LookCatalog {
        let looks = match &self.photo {
            Some(photo) => photo_look_entries(&photo.profiles),
            None => default_look_entries(),
        };
        let builtin_presets = self
            .builtin_presets
            .iter()
            .map(|p| BuiltinPresetEntry {
                id: p.id.clone(),
                name: p.name.clone(),
                group: p.group.clone(),
            })
            .collect();
        LookCatalog {
            looks,
            builtin_presets,
        }
    }

    /// Decodes a RAW (`.dng`, `.arw`, `.cr3`, `.raf`, `.nef`, `.orf`, `.rw2`, etc.)
    /// or rendered photo (`.jpg`, `.png`, `.webp`) into a bounded preview proxy
    /// (`max_preview_edge`, default 1600px). Explicitly reports clear errors for
    /// unsupported formats such as HEIC/HEIF.
    pub fn open_photo(
        &mut self,
        bytes: Vec<u8>,
        filename: &str,
        max_preview_edge: u32,
    ) -> Result<PhotoOpened> {
        ensure!(
            bytes.len() <= MAX_INPUT_BYTES,
            "Photo is too large for in-browser editing ({:.1} MB; maximum is {} MB).",
            bytes.len() as f64 / (1024. * 1024.),
            MAX_INPUT_BYTES / (1024 * 1024),
        );
        // Release the previous photo and CPU preview caches first to minimize peak 32-bit WASM memory.
        self.photo = None;
        self.cpu_renderer = PreviewRenderer::default();

        let edge = if max_preview_edge == 0 {
            DEFAULT_MAX_PREVIEW_EDGE
        } else {
            max_preview_edge.clamp(256, 4096)
        };
        let lenses = LensProfiles::none();
        let opened = open_bytes(bytes, filename, &lenses, Cancel::NEVER)?;
        let (is_raw, orig_w, orig_h, decoded) = match opened {
            Opened::Raw(raw) => {
                let (ow, oh) = (raw.metadata.width, raw.metadata.height);
                // Use half-size demosaic whenever the full sensor is more than 2x the preview edge
                // so 40–60 MP RAWs stay comfortably inside WASM's 32-bit linear memory limits.
                let decode_mode = if ow.max(oh) > edge.saturating_mul(2) {
                    Decode::Half
                } else {
                    Decode::Full(Default::default())
                };
                let image = raw.develop(decode_mode, Cancel::NEVER)?;
                (true, ow, oh, image)
            }
            Opened::Rendered(image) => {
                let (ow, oh) = (image.width, image.height);
                (false, ow, oh, image)
            }
        };

        let bounded = if decoded.width.max(decoded.height) > edge {
            develop::preview(&decoded, edge)
        } else {
            decoded
        };
        let thumb_source = if bounded.width.max(bounded.height) > LOOK_THUMB_BASE_EDGE {
            develop::preview(&bounded, LOOK_THUMB_BASE_EDGE)
        } else {
            bounded.clone()
        };
        let image = quality::with_recovered(bounded, Cancel::NEVER)?;
        let thumbnail_image = quality::with_recovered(thumb_source, Cancel::NEVER)?;
        let profiles = available_profiles(&image.metadata);
        let base_recipe = initial_recipe(&image.metadata, &profiles);
        let (as_shot_temp, as_shot_tint) = if image.metadata.is_rendered() {
            (0., 0.)
        } else {
            (base_recipe.temperature.round(), base_recipe.tint.round())
        };
        let profile_entries = photo_look_entries(&profiles);

        let open = OpenPhoto {
            image,
            thumbnail_image,
            profiles,
            base_recipe: base_recipe.clone(),
            recipe: base_recipe,
            active_preset: None,
            pending_gesture: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        };
        let state = build_edit_state(&open);
        let m = &open.image.metadata;
        let result = PhotoOpened {
            filename: filename.to_owned(),
            is_raw,
            width: open.image.width,
            height: open.image.height,
            original_width: orig_w,
            original_height: orig_h,
            camera_make: m.make.clone(),
            camera_model: m.model.clone(),
            lens_model: m.lens_model.clone(),
            iso: m.iso,
            shutter: m.shutter,
            aperture: m.aperture,
            focal_length: m.focal,
            as_shot_temp,
            as_shot_tint,
            profiles: profile_entries,
            state,
        };
        self.photo = Some(open);
        self.cpu_renderer = PreviewRenderer::default();
        Ok(result)
    }

    /// Selects a camera profile / Fuji-ish film look by ID or name and sets its
    /// Look Amount (`0.0..=2.0`, where `1.0` = 100%).
    ///
    /// Pass `record_history = false` during continuous Look Amount slider drags
    /// and `true` on release so the entire drag collapses into one Undo step.
    pub fn set_look(
        &mut self,
        look_id: &str,
        amount: f32,
        record_history: bool,
    ) -> Result<EditState> {
        let photo = self.photo_mut()?;
        let found = find_profile(&photo.profiles, look_id)
            .ok_or_else(|| anyhow!("Unknown look or camera profile: {look_id}"))?;
        let clamped_amount = if amount.is_finite() {
            amount.clamp(0., 2.)
        } else {
            1.
        };
        let mut next = photo.recipe.clone();
        next.choose_profile(Some(found), Some(&photo.image.metadata));
        next.profile_amount = clamped_amount;
        next.validate()?;

        let changed = next != photo.recipe;
        if !record_history {
            if changed && photo.pending_gesture.is_none() {
                photo.pending_gesture = Some(snapshot_of(photo));
            }
            if changed {
                photo.recipe = next;
                invalidate_preset_scaler(photo);
            }
        } else {
            commit_gesture_change(photo, next, true);
        }
        Ok(build_edit_state(photo))
    }

    /// Parses and applies a Lightroom `.xmp` preset string at `amount` (`0.0..=2.0`,
    /// where `1.0` = 100%). Reports skipped settings and any camera-profile fallback
    /// when the preset names an unbundled Adobe DCP/Look.
    pub fn apply_xmp_preset(&mut self, xmp_text: &str, amount: f32) -> Result<PresetApplied> {
        let preset = xmp::parse(Path::new("preset.xmp"), xmp_text)
            .context("Could not parse Lightroom XMP preset")?;
        self.apply_parsed_preset(&preset, amount)
    }

    /// Applies one of RAWmakase's built-in presets (by `id` from `list_looks()`).
    pub fn apply_builtin_preset(&mut self, preset_id: &str, amount: f32) -> Result<PresetApplied> {
        let preset = self
            .builtin_presets
            .iter()
            .find(|p| p.id == preset_id || p.name.eq_ignore_ascii_case(preset_id))
            .cloned()
            .ok_or_else(|| anyhow!("Unknown built-in preset: {preset_id}"))?;
        self.apply_parsed_preset(&preset, amount)
    }

    fn apply_parsed_preset(&mut self, preset: &xmp::Preset, amount: f32) -> Result<PresetApplied> {
        let photo = self.photo_mut()?;
        let clamped_amount = if amount.is_finite() {
            amount.clamp(0., 2.)
        } else {
            1.
        };
        // Apply over the current recipe so presets compose cleanly with the user's open edit.
        photo.pending_gesture = None;
        let before = photo.recipe.clone();
        let measures = Measures(&photo.image);
        let lensfun = LensfunHandle::none();
        let applied = presets::apply_to_photo(
            preset,
            &before,
            &photo.image.metadata,
            &photo.profiles,
            Some(&measures),
            &lensfun,
        )?;

        let profile_fallback = preset
            .profile_substitute(&photo.image.metadata, &photo.profiles)
            .map(|(requested, used)| format!("{requested} → {used}"))
            .or_else(|| {
                applied
                    .substitute
                    .as_ref()
                    .map(|used| format!("Fallback profile → {used}"))
            });

        let scaler = PresetAmount::new_any(before, applied.recipe.clone()).ok();
        let final_recipe = match &scaler {
            Some(s) => s.at(clamped_amount, &photo.image.metadata),
            None => applied.recipe.clone(),
        };

        push_undo(photo);
        photo.recipe = final_recipe;
        let active = ActivePresetState {
            name: preset.name.clone(),
            amount: clamped_amount,
            scaler,
            skipped: applied.skipped.clone(),
            profile_fallback: profile_fallback.clone(),
        };
        let supports_amount = active.scaler.is_some();
        photo.active_preset = Some(active);
        let state = build_edit_state(photo);
        Ok(PresetApplied {
            name: preset.name.clone(),
            skipped: applied.skipped,
            profile_fallback,
            amount: clamped_amount,
            supports_amount,
            state,
        })
    }

    /// Scales the currently applied XMP/built-in preset between `0.0` (0%) and `2.0` (200%).
    ///
    /// Pass `record_history = false` while dragging the Amount slider and `true`
    /// on release so Undo restores the pre-drag state in one step.
    pub fn set_preset_amount(&mut self, amount: f32, record_history: bool) -> Result<EditState> {
        let photo = self.photo_mut()?;
        let clamped = if amount.is_finite() {
            amount.clamp(0., 2.)
        } else {
            1.
        };
        let next_recipe = {
            let active = photo
                .active_preset
                .as_ref()
                .ok_or_else(|| anyhow!("No preset is currently applied"))?;
            let scaler = active
                .scaler
                .as_ref()
                .ok_or_else(|| anyhow!("The active preset does not support Amount scaling"))?;
            scaler.at(clamped, &photo.image.metadata)
        };
        let amount_changed = photo
            .active_preset
            .as_ref()
            .is_some_and(|a| (a.amount - clamped).abs() > 1e-4);
        let changed = next_recipe != photo.recipe || amount_changed;
        if !record_history {
            if changed && photo.pending_gesture.is_none() {
                photo.pending_gesture = Some(snapshot_of(photo));
            }
            if changed {
                photo.recipe = next_recipe;
                if let Some(active) = &mut photo.active_preset {
                    active.amount = clamped;
                }
            }
        } else {
            if let Some(pre) = photo.pending_gesture.take() {
                photo.recipe = next_recipe;
                if let Some(active) = &mut photo.active_preset {
                    active.amount = clamped;
                }
                if pre.recipe != photo.recipe {
                    push_undo_snapshot(photo, pre);
                }
            } else if changed {
                push_undo(photo);
                photo.recipe = next_recipe;
                if let Some(active) = &mut photo.active_preset {
                    active.amount = clamped;
                }
            }
        }
        Ok(build_edit_state(photo))
    }

    /// Applies a JSON Develop parameter patch.
    ///
    /// When `patch.record_history` is `Some(false)` (during continuous slider or
    /// curve drags), captures a single pre-gesture snapshot and commits it once
    /// the release event arrives with `record_history != Some(false)`.
    pub fn set_params(&mut self, patch: ParamsPatch) -> Result<EditState> {
        let photo = self.photo_mut()?;
        let record_history = patch.record_history.unwrap_or(true);
        let mut next = photo.recipe.clone();
        apply_patch(&mut next, &patch, &photo.image)?;

        let changed = next != photo.recipe;
        if !record_history {
            if changed && photo.pending_gesture.is_none() {
                photo.pending_gesture = Some(snapshot_of(photo));
            }
            if changed {
                photo.recipe = next;
                invalidate_preset_scaler(photo);
            }
        } else {
            commit_gesture_change(photo, next, true);
        }
        Ok(build_edit_state(photo))
    }

    /// Resets all Develop edits back to the photo's initial neutral/as-shot state.
    pub fn reset(&mut self) -> Result<EditState> {
        let photo = self.photo_mut()?;
        photo.pending_gesture = None;
        if photo.recipe != photo.base_recipe || photo.active_preset.is_some() {
            push_undo(photo);
            photo.recipe = photo.base_recipe.clone();
            photo.active_preset = None;
        }
        Ok(build_edit_state(photo))
    }

    /// Steps backward one edit in Undo history.
    pub fn undo(&mut self) -> Result<EditState> {
        let photo = self.photo_mut()?;
        photo.pending_gesture = None;
        if let Some(prev) = photo.undo_stack.pop() {
            let current = snapshot_of(photo);
            photo.redo_stack.push(current);
            photo.recipe = prev.recipe;
            photo.active_preset = prev.active_preset;
        }
        Ok(build_edit_state(photo))
    }

    /// Steps forward one edit in Redo history.
    pub fn redo(&mut self) -> Result<EditState> {
        let photo = self.photo_mut()?;
        photo.pending_gesture = None;
        if let Some(next) = photo.redo_stack.pop() {
            let current = snapshot_of(photo);
            photo.undo_stack.push(current);
            photo.recipe = next.recipe;
            photo.active_preset = next.active_preset;
        }
        Ok(build_edit_state(photo))
    }

    /// Samples the photo at normalized coordinates `(u, v)` in `0..=1` of the
    /// rendered frame and sets White Balance so that sampled area becomes neutral.
    pub fn pick_white_balance(&mut self, u: f32, v: f32) -> Result<EditState> {
        ensure!(
            u.is_finite() && v.is_finite(),
            "White balance coordinates must be finite"
        );
        let photo = self.photo_mut()?;
        // Flush any in-progress drag gesture onto the undo stack so pre-drag state is preserved.
        if let Some(pre) = photo.pending_gesture.take()
            && pre.recipe != photo.recipe
        {
            push_undo_snapshot(photo, pre);
        }
        let u = u.clamp(0., 1.);
        let v = v.clamp(0., 1.);
        // Prime Auto CA on the Web Worker's preview proxy so picking before the first
        // render matches a post-render pick, without blocking desktop's UI-thread caller
        // inside `develop::neutral_pick`.
        if photo.recipe.resolved(&photo.image.metadata).lens_ca {
            rawmakase_model::lens::auto_ca::prime(&photo.image);
        }
        let gains = develop::neutral_pick(&photo.image, &photo.recipe, u, v);
        let mut next = photo.recipe.clone();
        next.pick_white_balance(gains, &photo.image.metadata);
        next.auto_white_balance = None;
        next.validate()?;
        commit_gesture_change(photo, next, true);
        Ok(build_edit_state(photo))
    }

    /// Renders a tiny preview thumbnail of `look_id` over the open photo's cached
    /// low-resolution proxy without mutating session edits or history.
    pub fn render_look_thumbnail(&self, look_id: &str, max_edge: u32) -> Result<RenderedFrame> {
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        let found = find_profile(&photo.profiles, look_id)
            .ok_or_else(|| anyhow!("Unknown look or camera profile: {look_id}"))?;
        let edge = max_edge.clamp(32, LOOK_THUMB_BASE_EDGE);
        let mut preview_recipe = photo.recipe.clone();
        preview_recipe.choose_profile(Some(found), Some(&photo.thumbnail_image.metadata));
        preview_recipe.profile_amount = 1.0;
        preview_recipe.sharpening = 0.;
        preview_recipe.noise_luma = 0.;
        preview_recipe.noise_chroma = 0.;
        preview_recipe.validate()?;
        // Prime Auto CA from the main preview proxy (never the 160px thumbnail, which
        // shares `metadata.lateral_ca`) so render order cannot poison previews or exports.
        if preview_recipe.resolved(&photo.image.metadata).lens_ca {
            rawmakase_model::lens::auto_ca::prime(&photo.image);
        }
        let checked = preview_recipe.checked()?;
        let rendered = develop::render(&photo.thumbnail_image, &checked, edge, Cancel::NEVER)?;
        Ok(pack_rgba_only(&rendered, "cpu", 0.))
    }

    /// Renders the current edit on the reference CPU renderer.
    pub fn render_cpu(&mut self, max_edge: u32, render_ms: f64) -> Result<RenderedFrame> {
        self.render_cpu_with(max_edge, RenderOptions::default(), render_ms)
    }

    /// Renders the current edit on the reference CPU renderer with caller-selected
    /// histogram and clipping overlay options.
    pub fn render_cpu_with(
        &mut self,
        max_edge: u32,
        options: RenderOptions,
        render_ms: f64,
    ) -> Result<RenderedFrame> {
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        let quality::Output::Pixels(rendered, judged) = self.cpu_renderer.render_to(
            &photo.image,
            &photo.recipe,
            max_edge,
            None,
            Cancel::NEVER,
            None,
        )?
        else {
            anyhow::bail!("A render without a display gave a frame");
        };
        let mut frame = pack_judged_frame(
            &rendered,
            &judged,
            options.clip_overlay(),
            options.include_histogram,
            "cpu",
            render_ms,
        );
        frame.warnings = omitted_filter_warnings(&photo.recipe);
        Ok(frame)
    }

    /// Warning messages for any active extension filters omitted in the browser build.
    pub fn current_filter_warnings(&self) -> Vec<String> {
        self.photo
            .as_ref()
            .map_or_else(Vec::new, |p| omitted_filter_warnings(&p.recipe))
    }

    /// Renders the unmodified original photo (for instant Before/After split wipe).
    pub fn render_original_cpu(&mut self, max_edge: u32, render_ms: f64) -> Result<RenderedFrame> {
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        let quality::Output::Pixels(rendered, judged) = PreviewRenderer::default().render_to(
            &photo.image,
            &photo.base_recipe,
            max_edge,
            None,
            Cancel::NEVER,
            None,
        )?
        else {
            anyhow::bail!("A render without a display gave a frame");
        };
        Ok(pack_judged_frame(
            &rendered,
            &judged,
            ClipOverlay::NONE,
            true,
            "cpu",
            render_ms,
        ))
    }

    /// Access to the currently open image and recipe (for the WebGPU render path).
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn current_image_and_recipe(&self) -> Result<(&CameraImage, &Recipe)> {
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        Ok((&photo.image, &photo.recipe))
    }

    /// Access to the currently open image and untouched base recipe (for WebGPU Before/After).
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn current_image_and_base_recipe(&self) -> Result<(&CameraImage, &Recipe)> {
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        Ok((&photo.image, &photo.base_recipe))
    }

    /// Encodes the current edited photo as an sRGB JPEG in memory.
    pub fn export_jpeg(&mut self, quality: u8, max_edge: u32) -> Result<Vec<u8>> {
        self.export_image("jpeg", quality, max_edge)
    }

    /// Encodes the currently open preview proxy in `"jpeg"`, `"png"`, or `"webp"` format.
    pub fn export_image(&mut self, format: &str, quality: u8, max_edge: u32) -> Result<Vec<u8>> {
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        let checked = photo.recipe.checked()?;
        let rendered = develop::render(&photo.image, &checked, max_edge, Cancel::NEVER)?;
        let rgb = rendered.rgb8();
        encode_rgb8(rendered.width, rendered.height, &rgb, format, quality)
    }

    /// Decodes `bytes` on demand at export resolution and encodes the current edit
    /// as `"jpeg"`, `"png"`, or `"webp"`, allowing exports up to full sensor
    /// resolution (`max_edge == 0`) without retaining full-size buffers during editing.
    ///
    /// RAW sensors above 36 MP ([`FULL_EXPORT_MAX_PIXELS`]) decode at half resolution
    /// (`Decode::Half`) even when `max_edge == 0` to stay within 32-bit WebAssembly
    /// linear memory. When `bytes` is empty, falls back to exporting the open preview
    /// proxy.
    pub fn export_image_from_bytes(
        &mut self,
        bytes: Vec<u8>,
        filename: &str,
        format: &str,
        quality: u8,
        max_edge: u32,
    ) -> Result<Vec<u8>> {
        if bytes.is_empty() {
            return self.export_image(format, quality, max_edge);
        }
        let (image, recipe) = self.prepare_export_image_from_bytes(bytes, filename, max_edge)?;
        let checked = recipe.checked()?;
        let rendered = develop::render(&image, &checked, max_edge, Cancel::NEVER)?;
        let rgb = rendered.rgb8();
        encode_rgb8(rendered.width, rendered.height, &rgb, format, quality)
    }

    /// Decodes original file `bytes` for an on-demand high-resolution export and
    /// prepares the active recipe for the decoded image. RAW sensors above 36 MP
    /// ([`FULL_EXPORT_MAX_PIXELS`]) use half-size decode (`Decode::Half`) even when
    /// `max_edge == 0` to stay within 32-bit WebAssembly linear memory.
    pub(crate) fn prepare_export_image_from_bytes(
        &self,
        bytes: Vec<u8>,
        filename: &str,
        max_edge: u32,
    ) -> Result<(CameraImage, Recipe)> {
        ensure!(
            bytes.len() <= MAX_INPUT_BYTES,
            "Photo is too large for in-browser export ({:.1} MB; maximum is {} MB).",
            bytes.len() as f64 / (1024. * 1024.),
            MAX_INPUT_BYTES / (1024 * 1024),
        );
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        let recipe = photo.recipe.clone();
        let edge = if max_edge == 0 {
            0
        } else {
            max_edge.clamp(256, 8192)
        };
        let lenses = LensProfiles::none();
        let opened = open_bytes(bytes, filename, &lenses, Cancel::NEVER)?;
        let rendered_recipe = recipe.as_rendered();
        let required_source_edge = |meta: &Metadata, native_w: u32, native_h: u32| -> u32 {
            if edge == 0 {
                return 0;
            }
            let native_long = native_w.max(native_h).max(1);
            let geom = develop::Geometry::for_metadata(meta, rendered_recipe.as_ref());
            let cropped_long = geom.width.max(geom.height).max(1);
            let scaled = (f64::from(edge) * (f64::from(native_long) / f64::from(cropped_long)))
                .ceil() as u32;
            scaled.clamp(edge, native_long.max(edge))
        };
        let (decoded, source_edge) = match opened {
            Opened::Raw(raw) => {
                let (ow, oh) = (raw.metadata.width, raw.metadata.height);
                let src_edge = required_source_edge(&raw.metadata, ow, oh);
                let total_pixels = u64::from(ow) * u64::from(oh);
                let use_half = total_pixels > FULL_EXPORT_MAX_PIXELS
                    || (src_edge > 0 && ow.max(oh) > src_edge.saturating_mul(2));
                let mode = if use_half {
                    Decode::Half
                } else {
                    Decode::Full(Default::default())
                };
                (raw.develop(mode, Cancel::NEVER)?, src_edge)
            }
            Opened::Rendered(image) => {
                let src_edge = required_source_edge(&image.metadata, image.width, image.height);
                (image, src_edge)
            }
        };
        let bounded = if source_edge > 0 && decoded.width.max(decoded.height) > source_edge {
            develop::preview(&decoded, source_edge)
        } else {
            decoded
        };
        let recovered = quality::with_recovered(bounded, Cancel::NEVER)?;
        ensure!(
            recovered.metadata.is_rendered() == photo.image.metadata.is_rendered(),
            "Export source bytes do not match the currently open photo type"
        );
        Ok((recovered, recipe))
    }

    /// Exports the current active look, preset, and Develop adjustments as an
    /// Adobe/DaVinci `.cube` 3D LUT over a `size × size × size` sRGB lattice
    /// (`size == 0` defaults to `33`).
    pub fn export_cube_lut(&self, size: u32, title: &str) -> Result<String> {
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        let lut_size = if size == 0 {
            develop::DEFAULT_LUT_SIZE
        } else {
            size
        };
        develop::export_cube_lut(&photo.recipe, &photo.image.metadata, lut_size, title)
    }

    fn photo_mut(&mut self) -> Result<&mut OpenPhoto> {
        self.photo
            .as_mut()
            .ok_or_else(|| anyhow!("No photo is open"))
    }
}

/// Encodes tightly packed sRGB `rgb` (`width * height * 3`) into JPEG, PNG, or lossless WebP.
pub(crate) fn encode_rgb8(
    width: u32,
    height: u32,
    rgb: &[u8],
    format: &str,
    quality: u8,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity((width * height) as usize / 2);
    match format.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => {
            let q = quality.clamp(40, 100);
            let mut encoder = JpegEncoder::new_with_quality(&mut out, q);
            encoder
                .encode(rgb, width, height, image::ExtendedColorType::Rgb8)
                .context("Could not encode JPEG")?;
        }
        "png" => {
            PngEncoder::new(&mut out)
                .write_image(rgb, width, height, image::ExtendedColorType::Rgb8)
                .context("Could not encode PNG")?;
        }
        "webp" => {
            WebPEncoder::new_lossless(&mut out)
                .write_image(rgb, width, height, image::ExtendedColorType::Rgb8)
                .context("Could not encode WebP")?;
        }
        other => anyhow::bail!("Unsupported export format: {other}"),
    }
    ensure!(!out.is_empty(), "Encoded image was empty");
    Ok(out)
}

/// Encodes sRGB RGBA8 bytes (e.g. from WebGPU) into JPEG, PNG, or lossless WebP.
#[cfg(target_arch = "wasm32")]
pub(crate) fn encode_rgba8(
    width: u32,
    height: u32,
    rgba: &[u8],
    format: &str,
    quality: u8,
) -> Result<Vec<u8>> {
    let mut rgb = Vec::with_capacity((width * height) as usize * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    encode_rgb8(width, height, &rgb, format, quality)
}

/// Converts a [`Rendered`] sRGB float buffer into RGBA8 bytes without histogram computation.
fn pack_rgba_only(rendered: &Rendered, engine: &'static str, render_ms: f64) -> RenderedFrame {
    let mut rgba = Vec::with_capacity(rendered.pixels.len() * 4);
    for p in &rendered.pixels {
        rgba.push(unit_to_u8(p[0]));
        rgba.push(unit_to_u8(p[1]));
        rgba.push(unit_to_u8(p[2]));
        rgba.push(255);
    }
    RenderedFrame {
        width: rendered.width,
        height: rendered.height,
        rgba,
        histogram: HistogramBins {
            r: Vec::new(),
            g: Vec::new(),
            b: Vec::new(),
            luma: Vec::new(),
            clipped_highlights: false,
            clipped_shadows: false,
        },
        engine,
        render_ms,
        warnings: Vec::new(),
    }
}

/// Converts a [`Rendered`] sRGB float buffer into RGBA8 bytes, optionally painting
/// [`ClipOverlay`] warnings and computing Melissa RGB + Rec. 709 luma histograms.
fn pack_judged_frame(
    rendered: &Rendered,
    judged: &Judged,
    clip_overlay: ClipOverlay,
    include_histogram: bool,
    engine: &'static str,
    render_ms: f64,
) -> RenderedFrame {
    let mut rgb = Vec::with_capacity(rendered.pixels.len() * 3);
    let mut l_bins = if include_histogram {
        vec![0u32; 256]
    } else {
        Vec::new()
    };

    for p in &rendered.pixels {
        let r = unit_to_u8(p[0]);
        let g = unit_to_u8(p[1]);
        let b = unit_to_u8(p[2]);
        if include_histogram {
            let luma = ((54u32 * u32::from(r) + 183u32 * u32::from(g) + 19u32 * u32::from(b) + 128)
                >> 8) as usize;
            l_bins[luma.min(255)] += 1;
        }
        rgb.push(r);
        rgb.push(g);
        rgb.push(b);
    }

    if clip_overlay.any() {
        clip_overlay.paint(&mut rgb, judged);
    }

    let mut rgba = Vec::with_capacity(rendered.pixels.len() * 4);
    for px in rgb.as_chunks::<3>().0 {
        rgba.push(px[0]);
        rgba.push(px[1]);
        rgba.push(px[2]);
        rgba.push(255);
    }

    let (r, g, b, clipped_highlights, clipped_shadows) = if include_histogram {
        let total = judged.histogram.total().max(1) as f32;
        let clips_visibly = |counts: [u32; 3]| {
            counts
                .iter()
                .any(|&count| count as f32 / total > CLIPPED_SHARE)
        };
        (
            judged.histogram.bins[0].to_vec(),
            judged.histogram.bins[1].to_vec(),
            judged.histogram.bins[2].to_vec(),
            clips_visibly(judged.histogram.clipped.highlights),
            clips_visibly(judged.histogram.clipped.shadows),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new(), false, false)
    };

    RenderedFrame {
        width: rendered.width,
        height: rendered.height,
        rgba,
        histogram: HistogramBins {
            r,
            g,
            b,
            luma: l_bins,
            clipped_highlights,
            clipped_shadows,
        },
        engine,
        render_ms,
        warnings: Vec::new(),
    }
}

/// Structured warning messages for any active extension filters omitted in `rawmakase-wasm`.
pub(crate) fn omitted_filter_warnings(recipe: &Recipe) -> Vec<String> {
    if !recipe.has_active_filters() {
        return Vec::new();
    }
    let shown = recipe.as_rendered();
    let mut warnings = Vec::new();
    for f in shown.filters.iter().filter(|f| f.enabled) {
        warnings.push(format!(
            "Extension filter {}/{} is not available in the browser build",
            f.extension_id, f.filter_id
        ));
    }
    for m in shown
        .masks
        .iter()
        .filter(|m| !m.hidden && !m.components.is_empty() && m.amount > 0.)
    {
        for f in m.filters.iter().filter(|f| f.enabled) {
            warnings.push(format!(
                "Masked extension filter {}/{} is not available in the browser build",
                f.extension_id, f.filter_id
            ));
        }
    }
    warnings
}

/// Converts a [`Rendered`] sRGB float buffer into RGBA8 bytes and a 256-bin sRGB/Luma histogram.
pub fn pack_frame(rendered: &Rendered, engine: &'static str, render_ms: f64) -> RenderedFrame {
    let mut rgba = Vec::with_capacity(rendered.pixels.len() * 4);
    let mut r_bins = vec![0u32; 256];
    let mut g_bins = vec![0u32; 256];
    let mut b_bins = vec![0u32; 256];
    let mut l_bins = vec![0u32; 256];

    for p in &rendered.pixels {
        let r = unit_to_u8(p[0]);
        let g = unit_to_u8(p[1]);
        let b = unit_to_u8(p[2]);
        let luma = ((54u32 * u32::from(r) + 183u32 * u32::from(g) + 19u32 * u32::from(b) + 128)
            >> 8) as usize;
        rgba.push(r);
        rgba.push(g);
        rgba.push(b);
        rgba.push(255);
        r_bins[usize::from(r)] += 1;
        g_bins[usize::from(g)] += 1;
        b_bins[usize::from(b)] += 1;
        l_bins[luma.min(255)] += 1;
    }

    let total = rendered.pixels.len().max(1) as f32;
    let clipped_highlights = [r_bins[255], g_bins[255], b_bins[255]]
        .iter()
        .any(|&count| count as f32 / total > CLIPPED_SHARE);
    let clipped_shadows = [r_bins[0], g_bins[0], b_bins[0]]
        .iter()
        .any(|&count| count as f32 / total > CLIPPED_SHARE);

    RenderedFrame {
        width: rendered.width,
        height: rendered.height,
        rgba,
        histogram: HistogramBins {
            r: r_bins,
            g: g_bins,
            b: b_bins,
            luma: l_bins,
            clipped_highlights,
            clipped_shadows,
        },
        engine,
        render_ms,
        warnings: Vec::new(),
    }
}

fn snapshot_of(photo: &OpenPhoto) -> HistorySnapshot {
    HistorySnapshot {
        recipe: photo.recipe.clone(),
        active_preset: photo.active_preset.clone(),
    }
}

fn push_undo_snapshot(photo: &mut OpenPhoto, snapshot: HistorySnapshot) {
    photo.undo_stack.push(snapshot);
    if photo.undo_stack.len() > MAX_HISTORY_STEPS {
        photo.undo_stack.remove(0);
    }
    photo.redo_stack.clear();
}

fn push_undo(photo: &mut OpenPhoto) {
    let snap = snapshot_of(photo);
    push_undo_snapshot(photo, snap);
}

fn invalidate_preset_scaler(photo: &mut OpenPhoto) {
    if let Some(active) = &mut photo.active_preset {
        active.scaler = None;
    }
}

fn commit_gesture_change(photo: &mut OpenPhoto, next: Recipe, invalidate_scaler: bool) {
    if let Some(pre) = photo.pending_gesture.take() {
        let differed = next != pre.recipe;
        photo.recipe = next;
        if invalidate_scaler && differed {
            invalidate_preset_scaler(photo);
        }
        if differed {
            push_undo_snapshot(photo, pre);
        }
    } else if next != photo.recipe {
        push_undo(photo);
        photo.recipe = next;
        if invalidate_scaler {
            invalidate_preset_scaler(photo);
        }
    }
}

fn available_profiles(metadata: &Metadata) -> Vec<Arc<CameraProfile>> {
    if metadata.is_rendered() {
        let mut profiles = vec![Arc::new(CameraProfile::embedded(metadata))];
        profiles.extend(
            film_looks::listed_over_embedded(metadata)
                .into_iter()
                .map(Arc::new),
        );
        return profiles;
    }
    let mut profiles = ProfileLibrary::none().installed(metadata).0;
    // Guarantee RAWmakase Color appears first, followed by RAWmakase Standard, then Fuji-ish looks.
    profiles.sort_by_key(|p| match p.name.as_str() {
        builtin_profiles::COLOR => (0u8, p.name.clone()),
        builtin_profiles::STANDARD => (1u8, p.name.clone()),
        _ if p.enhanced.is_none() => (2u8, p.name.clone()),
        _ => (3u8, p.name.clone()),
    });
    profiles
}

fn initial_recipe(metadata: &Metadata, profiles: &[Arc<CameraProfile>]) -> Recipe {
    if metadata.is_rendered() {
        return Recipe::for_new_rendered(metadata);
    }
    let mut recipe = Recipe::with_profiles(metadata, profiles);
    // Prefer RAWmakase Color as the vibrant starting profile when available.
    if let Some(color) = profiles.iter().find(|p| p.name == builtin_profiles::COLOR) {
        recipe.choose_profile(Some(Arc::clone(color)), Some(metadata));
    }
    recipe
}

fn look_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '+' {
            if !prev_dash && !out.is_empty() {
                out.push('-');
            }
            out.push_str("plus-");
            prev_dash = true;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_owned()
}

fn photo_look_entries(profiles: &[Arc<CameraProfile>]) -> Vec<LookEntry> {
    profiles
        .iter()
        .map(|p| {
            let is_fuji = film_looks::names().any(|n| n == p.name);
            let group = if is_fuji { film_looks::GROUP } else { "Base" };
            LookEntry {
                id: look_slug(&p.name),
                name: p.name.clone(),
                group: group.to_owned(),
                monochrome: is_monochrome(Some(p.as_ref())),
                supports_amount: p.supports_amount(),
            }
        })
        .collect()
}

fn default_look_entries() -> Vec<LookEntry> {
    let mut entries = vec![
        LookEntry {
            id: look_slug(builtin_profiles::COLOR),
            name: builtin_profiles::COLOR.to_owned(),
            group: "Base".to_owned(),
            monochrome: false,
            supports_amount: false,
        },
        LookEntry {
            id: look_slug(builtin_profiles::STANDARD),
            name: builtin_profiles::STANDARD.to_owned(),
            group: "Base".to_owned(),
            monochrome: false,
            supports_amount: false,
        },
    ];
    for name in film_looks::names() {
        let mono = name.starts_with("Monochrome")
            || name.starts_with("Acros")
            || name.starts_with("Sepia");
        entries.push(LookEntry {
            id: look_slug(name),
            name: name.to_owned(),
            group: film_looks::GROUP.to_owned(),
            monochrome: mono,
            supports_amount: true,
        });
    }
    entries
}

fn find_profile(profiles: &[Arc<CameraProfile>], look_id: &str) -> Option<Arc<CameraProfile>> {
    profiles
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(look_id) || look_slug(&p.name) == look_id)
        .cloned()
}

fn build_edit_state(photo: &OpenPhoto) -> EditState {
    let active_name = photo
        .recipe
        .profile
        .as_deref()
        .map(|p| p.name.as_str())
        .unwrap_or_else(|| {
            if photo.image.metadata.is_rendered() {
                "Embedded"
            } else {
                builtin_profiles::STANDARD
            }
        });
    let supports_amount = photo
        .recipe
        .profile
        .as_deref()
        .is_some_and(CameraProfile::supports_amount);
    EditState {
        active_look_id: look_slug(active_name),
        active_look_name: active_name.to_owned(),
        look_amount: photo.recipe.profile_amount,
        look_supports_amount: supports_amount,
        active_preset: photo.active_preset.as_ref().map(ActivePresetState::summary),
        params: ParamsState::from_recipe(&photo.recipe, &photo.image.metadata),
        can_undo: !photo.undo_stack.is_empty(),
        can_redo: !photo.redo_stack.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{ColorGradingPatch, CurvesPatch, GradingWheel, HslEntryPatch};

    fn sample_dng_bytes() -> Vec<u8> {
        let path = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/charts/fujifilm-x100vi-d65.dng");
        std::fs::read(path).expect("sample DNG fixture")
    }

    fn sample_jpeg_bytes() -> Vec<u8> {
        let mut img = image::RgbImage::new(128, 96);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([
                ((x * 2) % 255) as u8,
                ((y * 2) % 255) as u8,
                (((x + y) * 3) % 255) as u8,
            ]);
        }
        let mut buf = Vec::new();
        JpegEncoder::new_with_quality(&mut buf, 90)
            .encode(
                img.as_raw(),
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        buf
    }

    #[test]
    fn list_looks_exposes_base_and_all_20_fuji_ish_looks() {
        let session = Session::new();
        let catalog = session.list_looks();
        let fuji_count = catalog
            .looks
            .iter()
            .filter(|l| l.group == film_looks::GROUP)
            .count();
        assert_eq!(fuji_count, 20);
        assert!(catalog.looks.iter().any(|l| l.name == "RAWmakase Color"));
        assert!(catalog.looks.iter().any(|l| l.name == "RAWmakase Standard"));
        assert!(catalog.looks.iter().any(|l| l.name == "Classic Chrome-ish"));
        assert!(!catalog.builtin_presets.is_empty());
    }

    #[test]
    fn rejects_heic_clearly_without_panicking() {
        let mut session = Session::new();
        let err = session
            .open_photo(
                vec![0, 0, 0, 24, b'f', b't', b'y', b'p', b'h', b'e', b'i', b'c'],
                "IMG_0001.HEIC",
                1600,
            )
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("HEIC"), "expected HEIC message, got: {msg}");
    }

    #[test]
    fn opens_real_dng_applies_fuji_look_sliders_undo_redo_and_exports_jpeg() {
        let mut session = Session::new();
        let opened = session
            .open_photo(sample_dng_bytes(), "fujifilm-x100vi-d65.dng", 800)
            .expect("open real DNG");
        assert!(opened.is_raw);
        assert!(opened.width <= 800 && opened.height <= 800);
        assert_eq!(opened.camera_make, "Fujifilm");
        assert!(
            opened
                .profiles
                .iter()
                .any(|p| p.name == "Classic Chrome-ish")
        );

        let base_frame = session.render_cpu(800, 1.0).unwrap();
        assert_eq!(
            base_frame.rgba.len(),
            (base_frame.width * base_frame.height * 4) as usize
        );
        assert_eq!(base_frame.histogram.r.len(), 256);
        let base_sum: u64 = base_frame.rgba.iter().map(|&b| u64::from(b)).sum();

        // Apply Fuji-ish look
        let look_state = session.set_look("classic-chrome-ish", 1.25, true).unwrap();
        assert_eq!(look_state.active_look_name, "Classic Chrome-ish");
        assert!((look_state.look_amount - 1.25).abs() < 1e-4);
        assert!(look_state.can_undo);

        // Apply rich Develop controls
        let edited = session
            .set_params(ParamsPatch {
                exposure: Some(0.8),
                contrast: Some(25.),
                highlights: Some(-30.),
                shadows: Some(35.),
                vibrance: Some(20.),
                clarity: Some(15.),
                dehaze: Some(10.),
                parametric_lights: Some(15.),
                curves: Some(CurvesPatch {
                    master: Some(vec![[0., 0.05], [0.5, 0.55], [1., 0.95]]),
                    ..Default::default()
                }),
                hsl_entry: Some(HslEntryPatch {
                    band: 0,
                    channel: 1,
                    value: 30.,
                }),
                grading: Some(ColorGradingPatch {
                    shadows: Some(GradingWheel {
                        hue: 220.,
                        sat: 20.,
                        lum: -5.,
                    }),
                    blending: Some(60.),
                    balance: Some(-10.),
                    ..Default::default()
                }),
                grain_amount: Some(25.),
                vignette_amount: Some(-20.),
                ..Default::default()
            })
            .unwrap();
        assert!((edited.params.exposure - 0.8).abs() < 1e-2);
        assert_eq!(edited.params.hsl[0][1], 30.);
        assert_eq!(edited.params.grain_amount, 25.);
        assert_eq!(edited.params.vignette_amount, -20.);

        let edited_frame = session.render_cpu(800, 1.0).unwrap();
        let edited_sum: u64 = edited_frame.rgba.iter().map(|&b| u64::from(b)).sum();
        assert_ne!(
            base_sum, edited_sum,
            "edits must visibly change rendered pixels"
        );

        // Undo & Redo
        let undone = session.undo().unwrap();
        assert!((undone.params.exposure - 0.).abs() < 1e-2);
        assert!(undone.can_redo);
        let redone = session.redo().unwrap();
        assert!((redone.params.exposure - 0.8).abs() < 1e-2);

        // Export JPEG
        let jpeg = session.export_jpeg(88, 800).unwrap();
        assert!(jpeg.starts_with(&[0xff, 0xd8, 0xff]));
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert!(decoded.width() <= 800 && decoded.height() <= 800);
    }

    #[test]
    fn applies_xmp_preset_with_amount_scaling_and_profile_fallback_on_jpeg() {
        let mut session = Session::new();
        let opened = session
            .open_photo(sample_jpeg_bytes(), "sample.jpg", 800)
            .expect("open JPEG");
        assert!(!opened.is_raw);
        assert!(opened.profiles.iter().any(|p| p.name == "Velvia-ish"));

        let xmp = r#"
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:PresetType="Normal"
    crs:SupportsAmount="False"
    crs:ProcessVersion="11.0"
    crs:Exposure2012="+0.50"
    crs:Contrast2012="+20"
    crs:Shadows2012="+40"
    crs:CameraProfile="Adobe Vivid"
    crs:HasSettings="True">
   <crs:Name><rdf:Alt><rdf:li xml:lang="x-default">PixelPeeper Test</rdf:li></rdf:Alt></crs:Name>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;

        let applied = session.apply_xmp_preset(xmp, 1.0).expect("apply XMP");
        assert_eq!(applied.name, "PixelPeeper Test");
        assert!(applied.supports_amount);
        assert!((applied.state.params.contrast - 20.).abs() < 1.);

        // Scale to 150%
        let scaled = session.set_preset_amount(1.5, true).unwrap();
        assert!((scaled.params.contrast - 30.).abs() < 1.);

        // Scale to 0% restores pre-preset values
        let zeroed = session.set_preset_amount(0.0, true).unwrap();
        assert!(zeroed.params.contrast.abs() < 1.);

        // Manual edit invalidates preset amount scaler so subsequent Amount drags cannot drop edits
        let manual = session
            .set_params(ParamsPatch {
                exposure: Some(0.9),
                ..Default::default()
            })
            .unwrap();
        assert!(!manual.active_preset.as_ref().unwrap().supports_amount);
    }

    /// A curve that goes on above white, as an HDR preset's, comes back from the page as
    /// it went out.
    #[test]
    fn a_curve_above_white_round_trips_through_the_page() {
        let mut session = Session::new();
        session
            .open_photo(sample_jpeg_bytes(), "curve.jpg", 800)
            .unwrap();
        let points = vec![[0., 0.], [1., 180. / 255.], [500. / 255., 476. / 255.]];
        let state = session
            .set_params(ParamsPatch {
                curves: Some(crate::params::CurvesPatch {
                    master: Some(points.clone()),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(state.params.curves.master, points);
    }

    #[test]
    fn drag_gesture_records_single_undo_step_back_to_pre_drag_state() {
        let mut session = Session::new();
        session
            .open_photo(sample_jpeg_bytes(), "drag.jpg", 800)
            .unwrap();

        // Simulate slider drag (multiple record_history=false updates followed by commit with same value)
        session
            .set_params(ParamsPatch {
                record_history: Some(false),
                exposure: Some(0.25),
                ..Default::default()
            })
            .unwrap();
        session
            .set_params(ParamsPatch {
                record_history: Some(false),
                exposure: Some(0.75),
                ..Default::default()
            })
            .unwrap();
        let committed = session
            .set_params(ParamsPatch {
                record_history: Some(true),
                exposure: Some(0.75),
                ..Default::default()
            })
            .unwrap();
        assert!(committed.can_undo);
        assert!((committed.params.exposure - 0.75).abs() < 1e-2);

        // One Undo must jump all the way back to 0.0 (pre-drag), not 0.25 or 0.75.
        let undone = session.undo().unwrap();
        assert!(undone.params.exposure.abs() < 1e-2);
        assert!(!undone.can_undo);
        assert!(undone.can_redo);

        // Redo restores 0.75
        let redone = session.redo().unwrap();
        assert!((redone.params.exposure - 0.75).abs() < 1e-2);

        // Look amount drag collapses into one Undo step too
        session.set_look("classic-chrome-ish", 0.5, false).unwrap();
        let look_done = session.set_look("classic-chrome-ish", 1.4, true).unwrap();
        assert!((look_done.look_amount - 1.4).abs() < 1e-3);
        let look_undone = session.undo().unwrap();
        assert_eq!(look_undone.active_look_name, "Embedded");
    }

    #[test]
    fn rejects_oversized_input_before_decoding() {
        let mut session = Session::new();
        let err = session
            .open_photo(vec![0u8; MAX_INPUT_BYTES + 1], "huge.dng", 1600)
            .unwrap_err();
        assert!(format!("{err:#}").contains("too large"));
    }

    #[test]
    fn cpu_render_counts_melissa_rgb_histogram_matching_judged() {
        let mut session = Session::new();
        // Saturated green pushed beyond sRGB clips red to 0 in sRGB, not in Melissa RGB.
        let mut img = image::RgbImage::new(32, 24);
        for px in img.pixels_mut() {
            *px = image::Rgb([15, 220, 35]);
        }
        let mut bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut bytes, 95)
            .encode_image(&img)
            .unwrap();
        session.open_photo(bytes, "green.jpg", 800).unwrap();
        session
            .set_params(ParamsPatch {
                saturation: Some(1.0),
                ..Default::default()
            })
            .unwrap();

        let frame = session.render_cpu(800, 1.0).unwrap();
        let photo = session.photo.as_ref().unwrap();
        let quality::Output::Pixels(rendered, judged) = PreviewRenderer::default()
            .render_to(&photo.image, &photo.recipe, 800, None, Cancel::NEVER, None)
            .unwrap()
        else {
            panic!("CPU render without display should yield pixels");
        };
        assert_eq!(frame.histogram.r, judged.histogram.bins[0]);
        assert_eq!(frame.histogram.g, judged.histogram.bins[1]);
        assert_eq!(frame.histogram.b, judged.histogram.bins[2]);
        assert_eq!(
            frame.histogram.luma.iter().sum::<u32>(),
            frame.width * frame.height
        );
        // Confirm sRGB bytes would have counted differently (crushed red in bin 0).
        let srgb = pack_frame(&rendered, "cpu", 1.0);
        assert_ne!(frame.histogram.r, srgb.histogram.r);
    }

    #[test]
    fn exports_33_cubed_identity_and_edited_cube_luts_on_jpeg_and_raw() {
        let mut session = Session::new();
        assert!(session.export_cube_lut(33, "Empty").is_err());

        session
            .open_photo(sample_jpeg_bytes(), "sample.jpg", 800)
            .unwrap();
        // Default size (0 -> 33) produces 35,937 entries with valid Adobe .cube headers.
        let cube33 = session.export_cube_lut(0, "Neutral Look").unwrap();
        let lines: Vec<&str> = cube33.lines().collect();
        assert_eq!(lines[1], "TITLE \"Neutral Look\"");
        assert_eq!(lines[2], "LUT_3D_SIZE 33");
        assert_eq!(lines[3], "DOMAIN_MIN 0.0 0.0 0.0");
        assert_eq!(lines[4], "DOMAIN_MAX 1.0 1.0 1.0");
        let data_lines = &lines[6..];
        assert_eq!(data_lines.len(), 33 * 33 * 33);
        assert_eq!(data_lines[0], "0.000000 0.000000 0.000000");
        let last_rgb: Vec<f32> = data_lines[data_lines.len() - 1]
            .split_whitespace()
            .map(|v| v.parse::<f32>().unwrap())
            .collect();
        assert_eq!(last_rgb.len(), 3);
        assert!(
            last_rgb.iter().all(|v| (v - 1.0).abs() < 1e-4),
            "Expected white corner near 1.0, got {last_rgb:?}"
        );

        // Invalid size errors cleanly.
        assert!(session.export_cube_lut(1, "Too small").is_err());
        assert!(session.export_cube_lut(66, "Too large").is_err());

        // Real DNG + Fuji film look + Develop sliders.
        session
            .open_photo(sample_dng_bytes(), "fujifilm-x100vi-d65.dng", 800)
            .unwrap();
        session.set_look("classic-chrome-ish", 1.25, true).unwrap();
        session
            .set_params(ParamsPatch {
                exposure: Some(0.5),
                contrast: Some(20.),
                highlights: Some(-25.),
                shadows: Some(30.),
                hsl_entry: Some(HslEntryPatch {
                    band: 0,
                    channel: 1,
                    value: 25.,
                }),
                grading: Some(ColorGradingPatch {
                    shadows: Some(GradingWheel {
                        hue: 210.,
                        sat: 25.,
                        lum: 0.,
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        let cc_cube = session.export_cube_lut(9, "Classic Chrome Edit").unwrap();
        assert!(cc_cube.contains("TITLE \"Classic Chrome Edit\""));
        assert!(cc_cube.contains("LUT_3D_SIZE 9"));
        let cc_data: Vec<&str> = cc_cube.lines().skip(6).collect();
        assert_eq!(cc_data.len(), 9 * 9 * 9);
        assert_ne!(cc_data[364], "0.500000 0.500000 0.500000");

        // After resetting color grading, Acros-ish produces pure monochrome triples across the entire cube.
        session.reset().unwrap();
        session.set_look("acros-ish", 1.0, true).unwrap();
        let acros_cube = session.export_cube_lut(5, "Acros").unwrap();
        for line in acros_cube.lines().skip(6) {
            let rgb: Vec<f32> = line
                .split_whitespace()
                .map(|v| v.parse::<f32>().unwrap())
                .collect();
            assert_eq!(rgb.len(), 3);
            assert!(
                (rgb[0] - rgb[1]).abs() < 1e-4 && (rgb[1] - rgb[2]).abs() < 1e-4,
                "Expected monochrome Acros entry, got {line}"
            );
        }
    }

    #[test]
    fn detail_lens_vignette_crop_and_panel_bypass_round_trip_and_reset() {
        let mut session = Session::new();
        session
            .open_photo(sample_dng_bytes(), "fujifilm-x100vi-d65.dng", 800)
            .unwrap();

        let edited = session
            .set_params(ParamsPatch {
                sharpening: Some(75.),
                sharpening_radius: Some(1.4),
                sharpening_detail: Some(40.),
                sharpening_masking: Some(20.),
                noise_luma: Some(30.),
                noise_chroma: Some(25.),
                vignette_amount: Some(-35.),
                vignette_roundness: Some(40.),
                vignette_highlights: Some(60.),
                vignette_style: Some("color_priority".to_owned()),
                lens_builtin: Some(false),
                lens_ca: Some(true),
                lens_distortion: Some(120.),
                lens_vignetting: Some(80.),
                lens_manual_distortion: Some(-15.),
                crop: Some([0.1, 0.1, 0.9, 0.9]),
                straighten: Some(3.5),
                rotation: Some(1),
                flip_x: Some(true),
                flip_y: Some(false),
                ..Default::default()
            })
            .unwrap();

        assert_eq!(edited.params.sharpening, 75.);
        assert!((edited.params.sharpening_radius - 1.4).abs() < 1e-2);
        assert_eq!(edited.params.sharpening_detail, 40.);
        assert_eq!(edited.params.sharpening_masking, 20.);
        assert_eq!(edited.params.noise_luma, 30.);
        assert_eq!(edited.params.noise_chroma, 25.);
        assert_eq!(edited.params.vignette_roundness, 40.);
        assert_eq!(edited.params.vignette_highlights, 60.);
        assert_eq!(edited.params.vignette_style, "color_priority");
        assert!(!edited.params.lens_builtin);
        assert!(edited.params.lens_ca);
        assert_eq!(edited.params.lens_distortion, 120.);
        assert_eq!(edited.params.lens_vignetting, 80.);
        assert_eq!(edited.params.lens_manual_distortion, -15.);
        assert_eq!(edited.params.crop, [0.1, 0.1, 0.9, 0.9]);
        assert!((edited.params.straighten - 3.5).abs() < 1e-2);
        assert_eq!(edited.params.rotation, 1);
        assert!(edited.params.flip_x);
        assert!(!edited.params.flip_y);
        assert!(edited.params.panels.effects);

        // Panel bypass keeps stored slider values while altering the rendered frame.
        let with_effects = session.render_cpu(400, 0.).unwrap();
        let bypassed = session
            .set_params(ParamsPatch {
                panels: Some(crate::params::PanelSwitchesPatch {
                    effects: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        assert!(!bypassed.params.panels.effects);
        assert_eq!(bypassed.params.vignette_amount, -35.);
        let without_effects = session.render_cpu(400, 0.).unwrap();
        assert_ne!(with_effects.rgba, without_effects.rgba);

        // Editing a slider inside a bypassed panel automatically re-enables it.
        let reenabled = session
            .set_params(ParamsPatch {
                grain_amount: Some(15.),
                ..Default::default()
            })
            .unwrap();
        assert!(reenabled.params.panels.effects);

        // One-shot geometry actions preserve crop framing, respect active flips,
        // and negate straighten on mirror (delegating to `orientation::turn` / `mirror`).
        let rotated = session
            .set_params(ParamsPatch {
                action: Some("rotate_cw".to_owned()),
                ..Default::default()
            })
            .unwrap();
        // With `flip_x = true, flip_y = false`, a clockwise visual turn decrements `rotation`.
        assert_eq!(rotated.params.rotation, 0);
        let reset_crop = session
            .set_params(ParamsPatch {
                action: Some("reset_crop".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(reset_crop.params.crop, [0., 0., 1., 1.]);
        assert_eq!(reset_crop.params.rotation, 0);
        assert!(!reset_crop.params.flip_x);

        // Asymmetric crop turns and mirrors with the photo, and mirroring negates straighten.
        session
            .set_params(ParamsPatch {
                crop: Some([0., 0., 0.5, 1.]),
                straighten: Some(4.5),
                ..Default::default()
            })
            .unwrap();
        let turned_cw = session
            .set_params(ParamsPatch {
                action: Some("rotate_cw".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(turned_cw.params.rotation, 1);
        assert_eq!(turned_cw.params.crop, [0., 0., 1., 0.5]);
        assert!((turned_cw.params.straighten - 4.5).abs() < 1e-2);

        let turned_ccw = session
            .set_params(ParamsPatch {
                action: Some("rotate_ccw".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(turned_ccw.params.rotation, 0);
        assert_eq!(turned_ccw.params.crop, [0., 0., 0.5, 1.]);

        let flipped_h = session
            .set_params(ParamsPatch {
                action: Some("flip_h".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert!(flipped_h.params.flip_x);
        assert_eq!(flipped_h.params.crop, [0.5, 0., 1., 1.]);
        assert!((flipped_h.params.straighten + 4.5).abs() < 1e-2);

        let flipped_v = session
            .set_params(ParamsPatch {
                action: Some("flip_v".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert!(flipped_v.params.flip_y);
        assert_eq!(flipped_v.params.crop, [0.5, 0., 1., 1.]);
        assert!((flipped_v.params.straighten - 4.5).abs() < 1e-2);

        session
            .set_params(ParamsPatch {
                action: Some("reset_crop".to_owned()),
                ..Default::default()
            })
            .unwrap();

        // Straightened crops extending past 0..=1 (valid in `Recipe::CROP_RANGE`)
        // stay intact across rotate and flip actions instead of being clipped to 0..=1.
        let straightened_crop = [0.2349625, -0.03653884, 1.0481694, 0.15546864];
        {
            let photo = session.photo.as_mut().unwrap();
            photo.recipe.crop = straightened_crop;
            photo.recipe.straighten = -7.0;
            photo.recipe.rotation = 0;
            photo.recipe.flip_x = false;
            photo.recipe.flip_y = false;
        }
        let rotated_ext = session
            .set_params(ParamsPatch {
                action: Some("rotate_cw".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert!(
            rotated_ext.params.crop[2] > 1.0 && rotated_ext.params.crop[3] > 1.0,
            "rotate_cw must not clip straightened crop coordinates past 1.0: {:?}",
            rotated_ext.params.crop
        );
        let flipped_ext = session
            .set_params(ParamsPatch {
                action: Some("flip_h".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert!(
            flipped_ext.params.crop[0] < 0.0,
            "flip_h must not clip straightened crop coordinates below 0.0: {:?}",
            flipped_ext.params.crop
        );
        session
            .set_params(ParamsPatch {
                action: Some("reset_crop".to_owned()),
                ..Default::default()
            })
            .unwrap();

        // Edge-case f32 crop coordinates clamp cleanly without failing Recipe::validate(),
        // including when flipped or rotated across the 0.0 -> 1.0 boundary.
        for edge_crop in [
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.51, 0.0, 0.51, 1.0],
            [1.0, 0.0, 1.0, 1.0],
            [0.99, 0.99, 1.0, 1.0],
        ] {
            let clamped = session
                .set_params(ParamsPatch {
                    crop: Some(edge_crop),
                    ..Default::default()
                })
                .unwrap();
            assert!(clamped.params.crop[2] - clamped.params.crop[0] >= Recipe::MIN_CROP_SIZE);
            assert!(clamped.params.crop[3] - clamped.params.crop[1] >= Recipe::MIN_CROP_SIZE);
            for action in ["flip_h", "flip_v", "rotate_cw", "rotate_ccw"] {
                let next = session
                    .set_params(ParamsPatch {
                        action: Some(action.to_owned()),
                        ..Default::default()
                    })
                    .unwrap();
                assert!(next.params.crop[2] - next.params.crop[0] >= Recipe::MIN_CROP_SIZE);
                assert!(next.params.crop[3] - next.params.crop[1] >= Recipe::MIN_CROP_SIZE);
            }
        }

        // Panel resets also clear hidden/imported model state (point_colors, curve_saturation,
        // tone-curve levels/splits, lens_profile_choice, defringe_ranges).
        {
            let photo = session.photo.as_mut().unwrap();
            photo.recipe.point_colors.push(
                rawmakase_model::model::point_color::PointColor::sampled([0.1, 0.5, 0.5]),
            );
            photo.recipe.curve_saturation = 0.4;
            photo.recipe.black_point = 0.1;
            photo.recipe.white_point = 0.9;
            photo.recipe.midtone = 1.2;
            photo.recipe.effects.splits = [0.2, 0.5, 0.8];
            photo.recipe.lens_profile_choice.setup =
                rawmakase_model::lens::choice::LensProfileSetup::Custom;
            photo.recipe.effects.defringe_ranges = [[0.1, 0.2], [0.3, 0.4]];
        }
        session
            .set_params(ParamsPatch {
                action: Some("reset_hsl".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert!(
            session
                .photo
                .as_ref()
                .unwrap()
                .recipe
                .point_colors
                .is_empty()
        );

        session
            .set_params(ParamsPatch {
                action: Some("reset_tone_curve".to_owned()),
                ..Default::default()
            })
            .unwrap();
        {
            let r = &session.photo.as_ref().unwrap().recipe;
            let d = Recipe::default();
            assert_eq!(r.curve_saturation, d.curve_saturation);
            assert_eq!(r.black_point, d.black_point);
            assert_eq!(r.white_point, d.white_point);
            assert_eq!(r.midtone, d.midtone);
            assert_eq!(r.effects.splits, d.effects.splits);
        }

        session
            .set_params(ParamsPatch {
                action: Some("reset_lens".to_owned()),
                ..Default::default()
            })
            .unwrap();
        {
            let r = &session.photo.as_ref().unwrap().recipe;
            let d = Recipe::default();
            assert_eq!(r.lens_profile_choice, d.lens_profile_choice);
            assert_eq!(r.effects.defringe_ranges, d.effects.defringe_ranges);
        }

        // reset_detail on a RAW restores Lightroom RAW defaults (Sharpening 40, Radius 1.0, Color NR 25).
        let reset_detail = session
            .set_params(ParamsPatch {
                action: Some("reset_detail".to_owned()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(reset_detail.params.sharpening, 40.);
        assert!((reset_detail.params.sharpening_radius - 1.0).abs() < 1e-2);
        assert_eq!(reset_detail.params.sharpening_detail, 25.);
        assert_eq!(reset_detail.params.sharpening_masking, 0.);
        assert_eq!(reset_detail.params.noise_luma, 0.);
        assert_eq!(reset_detail.params.noise_chroma, 25.);
    }

    #[test]
    fn white_balance_eyedropper_clipping_overlay_look_thumbnail_and_multi_format_export() {
        let mut session = Session::new();
        let dng = sample_dng_bytes();
        session
            .open_photo(dng.clone(), "fujifilm-x100vi-d65.dng", 600)
            .unwrap();

        // A slider drag followed by pick_white_balance preserves the pre-drag Undo state.
        session
            .set_params(ParamsPatch {
                record_history: Some(false),
                exposure: Some(0.5),
                ..Default::default()
            })
            .unwrap();
        let picked = session.pick_white_balance(0.5, 0.5).unwrap();
        assert!(picked.can_undo);
        assert_eq!(picked.params.wb_mode, "custom");
        let after_first_undo = session.undo().unwrap();
        assert!((after_first_undo.params.exposure - 0.5).abs() < 1e-2);
        let after_second_undo = session.undo().unwrap();
        assert!(after_second_undo.params.exposure.abs() < 1e-2);

        // Re-pick WB for the remaining assertions.
        let picked = session.pick_white_balance(0.5, 0.5).unwrap();
        assert!(picked.can_undo);
        assert_eq!(picked.params.wb_mode, "custom");

        // Cheap look thumbnail renders small RGBA8 without changing edits or history.
        let before_undo = picked.can_undo;
        let thumb = session.render_look_thumbnail("velvia-ish", 96).unwrap();
        assert!(thumb.width <= 96 && thumb.height <= 96);
        assert_eq!(thumb.rgba.len(), (thumb.width * thumb.height * 4) as usize);
        assert!(thumb.histogram.r.is_empty());
        assert_eq!(
            session.photo.as_ref().unwrap().undo_stack.is_empty(),
            !before_undo
        );

        // Clipping overlay paints clipped highlights red when exposure is pushed high.
        session
            .set_params(ParamsPatch {
                exposure: Some(4.5),
                ..Default::default()
            })
            .unwrap();
        let plain = session
            .render_cpu_with(
                400,
                RenderOptions {
                    include_histogram: true,
                    clip_highlights: false,
                    clip_shadows: false,
                },
                0.,
            )
            .unwrap();
        assert!(plain.histogram.clipped_highlights);
        let clipped = session
            .render_cpu_with(
                400,
                RenderOptions {
                    include_histogram: true,
                    clip_highlights: true,
                    clip_shadows: false,
                },
                0.,
            )
            .unwrap();
        assert_ne!(plain.rgba, clipped.rgba);
        assert_eq!(plain.histogram.luma, clipped.histogram.luma);
        assert!(
            clipped
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[0] == 255 && px[1] == 40 && px[2] == 40),
            "Expected red highlight clipping warning pixels"
        );

        // Fast drag mode omits histogram bins while still rendering RGBA8.
        let fast = session
            .render_cpu_with(
                320,
                RenderOptions {
                    include_histogram: false,
                    clip_highlights: false,
                    clip_shadows: false,
                },
                0.,
            )
            .unwrap();
        assert!(fast.histogram.r.is_empty());
        assert_eq!(fast.rgba.len(), (fast.width * fast.height * 4) as usize);

        // Multi-format & full-res export from original file bytes exceeds the 600px preview proxy.
        let jpeg_hi = session
            .export_image_from_bytes(dng.clone(), "fujifilm-x100vi-d65.dng", "jpeg", 90, 1200)
            .unwrap();
        assert!(jpeg_hi.starts_with(&[0xff, 0xd8, 0xff]));
        let decoded_hi = image::load_from_memory(&jpeg_hi).unwrap();
        assert!(
            decoded_hi.width().max(decoded_hi.height()) > 600,
            "Full-bytes export should exceed the 600px preview proxy"
        );

        // Cropped export from original bytes preserves the requested target long edge
        // (without the crop-aware source_edge calculation, shrinking the ~970px fixture
        // to max_edge=400 before applying a 50% crop would only yield ~200px).
        session
            .set_params(ParamsPatch {
                crop: Some([0.25, 0.25, 0.75, 0.75]),
                ..Default::default()
            })
            .unwrap();
        let cropped_hi = session
            .export_image_from_bytes(dng, "fujifilm-x100vi-d65.dng", "jpeg", 90, 400)
            .unwrap();
        let decoded_cropped = image::load_from_memory(&cropped_hi).unwrap();
        assert_eq!(
            decoded_cropped.width().max(decoded_cropped.height()),
            400,
            "50% cropped export at max_edge=400 should reach 400px long edge"
        );

        let png = session.export_image("png", 90, 400).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));

        let webp = session.export_image("webp", 90, 400).unwrap();
        assert!(webp.starts_with(b"RIFF") && &webp[8..12] == b"WEBP");
    }

    #[test]
    fn auto_ca_primes_from_main_image_for_wb_pick_and_look_thumbnails_respecting_panel_bypass() {
        // Synthetic 1500x1000 disc grid with measurable radial lateral CA (red magnified
        // +0.08%, blue shrunk -0.05% about the centre), matching `thumbnails.rs`.
        let (w, h) = (1500u32, 1000u32);
        let (cx, cy) = (750f32, 500f32);
        let value = |x: f32, y: f32| {
            let (gx, gy) = ((x / 37.).fract() - 0.5, (y / 37.).fract() - 0.5);
            let d = (gx * gx + gy * gy).sqrt() * 37.;
            0.1 + 0.6 * (1. / (1. + ((d - 11.) / 1.2).exp()))
        };
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let at = |k: f32| {
                    let v = value(cx + dx / k + 1000., cy + dy / k + 1000.);
                    (v.clamp(0., 1.) * 255.).round() as u8
                };
                rgb.push(at(1.0008));
                rgb.push(at(1.));
                rgb.push(at(0.9995));
            }
        }
        let mut png_bytes = Vec::new();
        PngEncoder::new(&mut png_bytes)
            .write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();

        // 1. Disabled and panel-bypassed lens_ca never prime lateral_ca.
        let mut session = Session::new();
        session
            .open_photo(png_bytes.clone(), "ca-grid.png", 1500)
            .unwrap();
        assert!(
            session
                .photo
                .as_ref()
                .unwrap()
                .image
                .metadata
                .lateral_ca
                .get()
                .is_none()
        );
        session.render_look_thumbnail("velvia-ish", 96).unwrap();
        session.pick_white_balance(0.5, 0.5).unwrap();
        assert!(
            session
                .photo
                .as_ref()
                .unwrap()
                .image
                .metadata
                .lateral_ca
                .get()
                .is_none()
        );
        session
            .set_params(ParamsPatch {
                lens_ca: Some(true),
                panels: Some(crate::params::PanelSwitchesPatch {
                    lens_corrections: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        session.render_look_thumbnail("velvia-ish", 96).unwrap();
        session.pick_white_balance(0.5, 0.5).unwrap();
        assert!(
            session
                .photo
                .as_ref()
                .unwrap()
                .image
                .metadata
                .lateral_ca
                .get()
                .is_none(),
            "Bypassed Lens Corrections panel must not prime Auto CA"
        );

        // 2. Enabling lens_ca and calling render_look_thumbnail first primes lateral_ca
        //    from `photo.image` (measurable CA) rather than the 160px `thumbnail_image`.
        session
            .set_params(ParamsPatch {
                panels: Some(crate::params::PanelSwitchesPatch {
                    lens_corrections: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap();
        let (expected_from_main, from_thumb) = {
            let photo = session.photo.as_ref().unwrap();
            let main_px = photo.image.pixels.range(0..photo.image.pixels.len());
            let main_est = rawmakase_model::lens::auto_ca::estimate(
                &main_px,
                photo.image.width,
                photo.image.height,
                rawmakase_model::lens::auto_ca::centre(&photo.image.metadata),
            );
            let thumb_px = photo
                .thumbnail_image
                .pixels
                .range(0..photo.thumbnail_image.pixels.len());
            let thumb_est = rawmakase_model::lens::auto_ca::estimate(
                &thumb_px,
                photo.thumbnail_image.width,
                photo.thumbnail_image.height,
                rawmakase_model::lens::auto_ca::centre(&photo.thumbnail_image.metadata),
            );
            (main_est, thumb_est)
        };
        assert!(
            expected_from_main.is_some(),
            "CA test image must produce a measurable Auto CA curve on photo.image"
        );
        assert_ne!(
            from_thumb, expected_from_main,
            "160px thumbnail estimate must differ from photo.image so priming is observable"
        );

        session.render_look_thumbnail("velvia-ish", 96).unwrap();
        let primed = session
            .photo
            .as_ref()
            .unwrap()
            .image
            .metadata
            .lateral_ca
            .get()
            .expect("render_look_thumbnail with lens_ca enabled should prime lateral_ca");
        assert_eq!(primed, &expected_from_main);

        // 3. Enabling lens_ca and calling pick_white_balance before any render primes
        //    lateral_ca from `photo.image` and matches a post-render off-center pick.
        let mut pre_render = Session::new();
        pre_render
            .open_photo(png_bytes.clone(), "ca-grid.png", 1500)
            .unwrap();
        pre_render
            .set_params(ParamsPatch {
                lens_ca: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(
            pre_render
                .photo
                .as_ref()
                .unwrap()
                .image
                .metadata
                .lateral_ca
                .get()
                .is_none()
        );
        let picked_before = pre_render.pick_white_balance(0.92, 0.5).unwrap();
        let primed_by_pick = pre_render
            .photo
            .as_ref()
            .unwrap()
            .image
            .metadata
            .lateral_ca
            .get()
            .expect("pick_white_balance with lens_ca enabled should prime lateral_ca");
        assert_eq!(primed_by_pick, &expected_from_main);

        let mut post_render = Session::new();
        post_render
            .open_photo(png_bytes, "ca-grid.png", 1500)
            .unwrap();
        post_render
            .set_params(ParamsPatch {
                lens_ca: Some(true),
                ..Default::default()
            })
            .unwrap();
        post_render.render_cpu(400, 0.).unwrap();
        let picked_after = post_render.pick_white_balance(0.92, 0.5).unwrap();
        assert_eq!(
            (picked_before.params.temperature, picked_before.params.tint),
            (picked_after.params.temperature, picked_after.params.tint),
            "Pre-render WB pick with lens_ca enabled must match post-render WB pick"
        );
    }
}
