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
use image::codecs::jpeg::JpegEncoder;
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
    rendered::{Judged, Rendered, unit_to_u8},
};
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;

/// Default preview proxy long edge (px) to bound memory for 40–60 MP RAWs.
pub const DEFAULT_MAX_PREVIEW_EDGE: u32 = 1600;
/// Maximum raw input file size (150 MiB) accepted in 32-bit WASM linear memory.
pub const MAX_INPUT_BYTES: usize = 150 * 1024 * 1024;
const MAX_HISTORY_STEPS: usize = 80;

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
pub struct HistogramBins {
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    pub luma: Vec<u32>,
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
        let image = quality::with_recovered(bounded, Cancel::NEVER)?;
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

    /// Renders the current edit on the reference CPU renderer.
    pub fn render_cpu(&mut self, max_edge: u32, render_ms: f64) -> Result<RenderedFrame> {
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
        let mut frame = pack_judged_frame(&rendered, &judged, "cpu", render_ms);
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
        Ok(pack_judged_frame(&rendered, &judged, "cpu", render_ms))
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
        let photo = self
            .photo
            .as_ref()
            .ok_or_else(|| anyhow!("No photo is open"))?;
        let q = quality.clamp(40, 100);
        let checked = photo.recipe.checked()?;
        let rendered = develop::render(&photo.image, &checked, max_edge, Cancel::NEVER)?;
        let rgb = rendered.rgb8();
        let mut out = Vec::with_capacity((rendered.width * rendered.height) as usize / 2);
        let mut encoder = JpegEncoder::new_with_quality(&mut out, q);
        encoder
            .encode(
                &rgb,
                rendered.width,
                rendered.height,
                image::ExtendedColorType::Rgb8,
            )
            .context("Could not encode JPEG")?;
        ensure!(!out.is_empty(), "Encoded JPEG was empty");
        Ok(out)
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

/// Converts a [`Rendered`] sRGB float buffer into RGBA8 bytes, using `judged` for
/// the Melissa RGB R/G/B histogram bins (matching the WebGPU backend) and the
/// displayed sRGB bytes for Rec. 709 luma.
fn pack_judged_frame(
    rendered: &Rendered,
    judged: &Judged,
    engine: &'static str,
    render_ms: f64,
) -> RenderedFrame {
    let mut rgba = Vec::with_capacity(rendered.pixels.len() * 4);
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
        l_bins[luma.min(255)] += 1;
    }

    RenderedFrame {
        width: rendered.width,
        height: rendered.height,
        rgba,
        histogram: HistogramBins {
            r: judged.histogram.bins[0].to_vec(),
            g: judged.histogram.bins[1].to_vec(),
            b: judged.histogram.bins[2].to_vec(),
            luma: l_bins,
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

    RenderedFrame {
        width: rendered.width,
        height: rendered.height,
        rgba,
        histogram: HistogramBins {
            r: r_bins,
            g: g_bins,
            b: b_bins,
            luma: l_bins,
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
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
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
}
