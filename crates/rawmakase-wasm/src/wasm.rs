//! `wasm-bindgen` bindings for a browser Web Worker host.
use crate::params::ParamsPatch;
use crate::session::{HistogramBins, RenderOptions, RenderedFrame, Session, encode_rgba8};
use js_sys::{Array, Object, Reflect, Uint8Array};
use rawmakase_cancel::Cancel;
#[cfg(feature = "webgpu")]
use rawmakase_engine::develop::gpu::webgpu::{WebGpuFrame, WebGpuProcessor, WebGpuRenderOptions};
use serde::Serialize;
use wasm_bindgen::prelude::*;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GpuInitResult {
    backend: &'static str,
    adapter: Option<String>,
    fallback_reason: Option<String>,
}

/// Browser photo editor exposed to the Web Worker via `wasm-bindgen`.
#[wasm_bindgen]
pub struct WasmEditor {
    session: Session,
    #[cfg(feature = "webgpu")]
    webgpu: Option<WebGpuProcessor>,
}

impl Default for WasmEditor {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl WasmEditor {
    /// Creates a new editor instance (starts with CPU ready; call `init_gpu()`
    /// asynchronously to enable WebGPU when supported by the browser).
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            session: Session::new(),
            #[cfg(feature = "webgpu")]
            webgpu: None,
        }
    }

    /// Probes WebGPU asynchronously. Falls back gracefully to CPU without
    /// throwing when WebGPU is unavailable (Safari/Firefox/headless).
    pub async fn init_gpu(&mut self) -> Result<String, JsValue> {
        #[cfg(feature = "webgpu")]
        {
            match WebGpuProcessor::try_open().await {
                Ok(proc) => {
                    let adapter = proc.adapter_name().to_owned();
                    self.webgpu = Some(proc);
                    to_json_string(&GpuInitResult {
                        backend: "webgpu",
                        adapter: Some(adapter),
                        fallback_reason: None,
                    })
                }
                Err(err) => {
                    self.webgpu = None;
                    to_json_string(&GpuInitResult {
                        backend: "cpu",
                        adapter: None,
                        fallback_reason: Some(format!("{err:#}")),
                    })
                }
            }
        }
        #[cfg(not(feature = "webgpu"))]
        {
            to_json_string(&GpuInitResult {
                backend: "cpu",
                adapter: None,
                fallback_reason: Some("WebGPU feature disabled in build".to_owned()),
            })
        }
    }

    /// Returns JSON catalog of available profiles, all 20 Fuji-ish looks, and built-in presets.
    pub fn list_looks(&self) -> Result<String, JsValue> {
        to_json_string(&self.session.list_looks())
    }

    /// Decodes a RAW or rendered photo into a bounded preview proxy.
    ///
    /// Takes owned `Vec<u8>` directly from `wasm-bindgen` to avoid an extra
    /// full-file copy in 32-bit WASM linear memory.
    pub fn open_photo(
        &mut self,
        bytes: Vec<u8>,
        filename: &str,
        max_preview_edge: u32,
    ) -> Result<String, JsValue> {
        #[cfg(feature = "webgpu")]
        if let Some(gpu) = &mut self.webgpu {
            gpu.clear_caches();
        }
        let opened = self
            .session
            .open_photo(bytes, filename, max_preview_edge)
            .map_err(js_err)?;
        to_json_string(&opened)
    }

    /// Selects a profile or Fuji-ish film look and Look Amount (`0.0..=2.0`).
    pub fn set_look(
        &mut self,
        look_id: &str,
        amount: f32,
        record_history: bool,
    ) -> Result<String, JsValue> {
        let state = self
            .session
            .set_look(look_id, amount, record_history)
            .map_err(js_err)?;
        to_json_string(&state)
    }

    /// Parses and applies a Lightroom `.xmp` preset string with Amount (`0.0..=2.0`).
    pub fn apply_xmp_preset(&mut self, xmp_text: &str, amount: f32) -> Result<String, JsValue> {
        let applied = self
            .session
            .apply_xmp_preset(xmp_text, amount)
            .map_err(js_err)?;
        to_json_string(&applied)
    }

    /// Applies a built-in RAWmakase preset by ID with Amount (`0.0..=2.0`).
    pub fn apply_builtin_preset(
        &mut self,
        preset_id: &str,
        amount: f32,
    ) -> Result<String, JsValue> {
        let applied = self
            .session
            .apply_builtin_preset(preset_id, amount)
            .map_err(js_err)?;
        to_json_string(&applied)
    }

    /// Scales the active preset Amount (`0.0..=2.0`).
    pub fn set_preset_amount(
        &mut self,
        amount: f32,
        record_history: bool,
    ) -> Result<String, JsValue> {
        let state = self
            .session
            .set_preset_amount(amount, record_history)
            .map_err(js_err)?;
        to_json_string(&state)
    }

    /// Applies an incremental JSON patch of Develop parameters.
    pub fn set_params(&mut self, patch_json: &str) -> Result<String, JsValue> {
        let patch: ParamsPatch = serde_json::from_str(patch_json)
            .map_err(|e| JsValue::from_str(&format!("Invalid params JSON: {e}")))?;
        let state = self.session.set_params(patch).map_err(js_err)?;
        to_json_string(&state)
    }

    /// Samples normalized coordinates `(u, v)` (`0..=1`) on the rendered frame and
    /// sets White Balance so that sampled area becomes neutral.
    pub fn pick_white_balance(&mut self, u: f32, v: f32) -> Result<String, JsValue> {
        let state = self.session.pick_white_balance(u, v).map_err(js_err)?;
        to_json_string(&state)
    }

    /// Renders a tiny preview thumbnail of `look_id` on CPU from the cached
    /// low-resolution photo proxy without altering edits or Undo history.
    pub fn render_look_thumbnail(&self, look_id: &str, max_edge: u32) -> Result<JsValue, JsValue> {
        let start = now_ms();
        let frame = self
            .session
            .render_look_thumbnail(look_id, max_edge)
            .map_err(js_err)?;
        let elapsed = (now_ms() - start).max(0.);
        frame_to_js(RenderedFrame {
            render_ms: elapsed,
            ..frame
        })
    }

    /// Resets all Develop controls to initial photo defaults.
    pub fn reset(&mut self) -> Result<String, JsValue> {
        let state = self.session.reset().map_err(js_err)?;
        to_json_string(&state)
    }

    /// Undoes the last Develop edit.
    pub fn undo(&mut self) -> Result<String, JsValue> {
        let state = self.session.undo().map_err(js_err)?;
        to_json_string(&state)
    }

    /// Redoes the last undone Develop edit.
    pub fn redo(&mut self) -> Result<String, JsValue> {
        let state = self.session.redo().map_err(js_err)?;
        to_json_string(&state)
    }

    /// Renders the current Develop edit using WebGPU when available, falling back
    /// automatically to the reference CPU renderer.
    pub async fn render_preview(&mut self, max_edge: u32) -> Result<JsValue, JsValue> {
        self.render_preview_with(max_edge, true, false, false).await
    }

    /// Renders the current Develop edit with caller-selected histogram computation
    /// and highlight/shadow clipping overlays.
    ///
    /// Pass `include_histogram = false` during live slider drags when clipping
    /// overlays are off to skip the paired ProPhoto pass on WebGPU.
    pub async fn render_preview_with(
        &mut self,
        max_edge: u32,
        include_histogram: bool,
        clip_highlights: bool,
        clip_shadows: bool,
    ) -> Result<JsValue, JsValue> {
        let start = now_ms();
        let options = RenderOptions {
            include_histogram,
            clip_highlights,
            clip_shadows,
        };
        #[cfg(feature = "webgpu")]
        if let Some(gpu) = &mut self.webgpu {
            let (image, recipe) = self.session.current_image_and_recipe().map_err(js_err)?;
            let gpu_opts = WebGpuRenderOptions {
                include_histogram,
                clipping: options.clip_overlay(),
            };
            match gpu
                .render_preview_rgba_with(image, recipe, max_edge, gpu_opts, Cancel::NEVER)
                .await
            {
                Ok(Some(gpu_frame)) => {
                    let elapsed = (now_ms() - start).max(0.);
                    let mut rendered = webgpu_frame_to_rendered(gpu_frame, elapsed);
                    rendered.warnings = self.session.current_filter_warnings();
                    return frame_to_js(rendered);
                }
                Ok(None) => {}
                Err(_) => {
                    // Disable broken WebGPU device for this session and fall back cleanly.
                    self.webgpu = None;
                }
            }
        }
        let frame = self
            .session
            .render_cpu_with(max_edge, options, 0.)
            .map_err(js_err)?;
        let elapsed = (now_ms() - start).max(0.);
        frame_to_js(RenderedFrame {
            render_ms: elapsed,
            ..frame
        })
    }

    /// Renders the original untouched photo for Before/After comparison, using
    /// WebGPU when available and falling back to CPU.
    pub async fn render_original(&mut self, max_edge: u32) -> Result<JsValue, JsValue> {
        let start = now_ms();
        #[cfg(feature = "webgpu")]
        if let Some(gpu) = &mut self.webgpu {
            let (image, base_recipe) = self
                .session
                .current_image_and_base_recipe()
                .map_err(js_err)?;
            match gpu
                .render_preview_rgba(image, base_recipe, max_edge, Cancel::NEVER)
                .await
            {
                Ok(Some(gpu_frame)) => {
                    let elapsed = (now_ms() - start).max(0.);
                    return frame_to_js(webgpu_frame_to_rendered(gpu_frame, elapsed));
                }
                Ok(None) => {}
                Err(_) => {
                    self.webgpu = None;
                }
            }
        }
        let frame = self
            .session
            .render_original_cpu(max_edge, 0.)
            .map_err(js_err)?;
        let elapsed = (now_ms() - start).max(0.);
        frame_to_js(RenderedFrame {
            render_ms: elapsed,
            ..frame
        })
    }

    /// Exports the current edited photo as a client-side JPEG byte array.
    pub fn export_jpeg(&mut self, quality: u8, max_edge: u32) -> Result<Uint8Array, JsValue> {
        let bytes = self
            .session
            .export_jpeg(quality, max_edge)
            .map_err(js_err)?;
        Ok(Uint8Array::from(bytes.as_slice()))
    }

    /// Exports the current edited photo in `"jpeg"`, `"png"`, or `"webp"` format,
    /// using WebGPU when available and falling back to CPU.
    pub async fn export_image(
        &mut self,
        format: &str,
        quality: u8,
        max_edge: u32,
    ) -> Result<Uint8Array, JsValue> {
        #[cfg(feature = "webgpu")]
        if let Some(gpu) = &mut self.webgpu {
            let (image, recipe) = self.session.current_image_and_recipe().map_err(js_err)?;
            let gpu_opts = WebGpuRenderOptions {
                include_histogram: false,
                clipping: rawmakase_model::rendered::ClipOverlay::NONE,
            };
            match gpu
                .render_preview_rgba_with(image, recipe, max_edge, gpu_opts, Cancel::NEVER)
                .await
            {
                Ok(Some(gpu_frame)) => {
                    let bytes = encode_rgba8(
                        gpu_frame.width,
                        gpu_frame.height,
                        &gpu_frame.rgba,
                        format,
                        quality,
                    )
                    .map_err(js_err)?;
                    return Ok(Uint8Array::from(bytes.as_slice()));
                }
                Ok(None) => {}
                Err(_) => {
                    self.webgpu = None;
                }
            }
        }
        let bytes = self
            .session
            .export_image(format, quality, max_edge)
            .map_err(js_err)?;
        Ok(Uint8Array::from(bytes.as_slice()))
    }

    /// Decodes original file `bytes` on demand for a higher-resolution (or full-res
    /// when `max_edge == 0`, with RAW sensors above 36 MP falling back to half-size
    /// decode to stay within 32-bit WASM linear memory) export in `"jpeg"`, `"png"`,
    /// or `"webp"` format, using WebGPU when available and falling back cleanly to CPU.
    pub async fn export_image_from_bytes(
        &mut self,
        bytes: Vec<u8>,
        filename: &str,
        format: &str,
        quality: u8,
        max_edge: u32,
    ) -> Result<Uint8Array, JsValue> {
        if bytes.is_empty() {
            return self.export_image(format, quality, max_edge).await;
        }
        let (image, recipe) = self
            .session
            .prepare_export_image_from_bytes(bytes, filename, max_edge)
            .map_err(js_err)?;
        #[cfg(feature = "webgpu")]
        if let Some(gpu) = &mut self.webgpu {
            let gpu_opts = WebGpuRenderOptions {
                include_histogram: false,
                clipping: rawmakase_model::rendered::ClipOverlay::NONE,
            };
            match gpu
                .render_preview_rgba_with(&image, &recipe, max_edge, gpu_opts, Cancel::NEVER)
                .await
            {
                Ok(Some(gpu_frame)) => {
                    // Release oversized full-res export buffers so interactive previews stay lean.
                    gpu.clear_caches();
                    let out = encode_rgba8(
                        gpu_frame.width,
                        gpu_frame.height,
                        &gpu_frame.rgba,
                        format,
                        quality,
                    )
                    .map_err(js_err)?;
                    return Ok(Uint8Array::from(out.as_slice()));
                }
                Ok(None) => {
                    // Release any caches touched before GPU declined so CPU fallback gets full memory.
                    gpu.clear_caches();
                }
                Err(_) => {
                    self.webgpu = None;
                }
            }
        }
        let checked = recipe.checked().map_err(js_err)?;
        let rendered = rawmakase_engine::develop::render(&image, &checked, max_edge, Cancel::NEVER)
            .map_err(js_err)?;
        let rgb = rendered.rgb8();
        let out =
            crate::session::encode_rgb8(rendered.width, rendered.height, &rgb, format, quality)
                .map_err(js_err)?;
        Ok(Uint8Array::from(out.as_slice()))
    }

    /// Exports the current active look and Develop edits as an Adobe/DaVinci
    /// `.cube` 3D LUT string (`size == 0` defaults to `33`).
    pub fn export_cube_lut(&self, size: u32, title: &str) -> Result<String, JsValue> {
        self.session.export_cube_lut(size, title).map_err(js_err)
    }
}

#[cfg(feature = "webgpu")]
fn webgpu_frame_to_rendered(frame: WebGpuFrame, render_ms: f64) -> RenderedFrame {
    RenderedFrame {
        width: frame.width,
        height: frame.height,
        rgba: frame.rgba,
        histogram: HistogramBins {
            r: frame.histogram_r,
            g: frame.histogram_g,
            b: frame.histogram_b,
            luma: frame.histogram_luma,
            clipped_highlights: frame.clipped_highlights,
            clipped_shadows: frame.clipped_shadows,
        },
        engine: "webgpu",
        render_ms,
        warnings: Vec::new(),
    }
}

fn frame_to_js(frame: RenderedFrame) -> Result<JsValue, JsValue> {
    let obj = Object::new();
    Reflect::set(&obj, &"width".into(), &JsValue::from(frame.width))?;
    Reflect::set(&obj, &"height".into(), &JsValue::from(frame.height))?;
    Reflect::set(
        &obj,
        &"rgba".into(),
        &Uint8Array::from(frame.rgba.as_slice()).into(),
    )?;
    Reflect::set(&obj, &"engine".into(), &JsValue::from_str(frame.engine))?;
    Reflect::set(&obj, &"renderMs".into(), &JsValue::from(frame.render_ms))?;
    let warnings = Array::new_with_length(frame.warnings.len() as u32);
    for (i, w) in frame.warnings.iter().enumerate() {
        warnings.set(i as u32, JsValue::from_str(w));
    }
    Reflect::set(&obj, &"warnings".into(), &warnings.into())?;

    let hist = Object::new();
    Reflect::set(&hist, &"r".into(), &u32_vec_to_js(&frame.histogram.r))?;
    Reflect::set(&hist, &"g".into(), &u32_vec_to_js(&frame.histogram.g))?;
    Reflect::set(&hist, &"b".into(), &u32_vec_to_js(&frame.histogram.b))?;
    Reflect::set(&hist, &"luma".into(), &u32_vec_to_js(&frame.histogram.luma))?;
    Reflect::set(
        &hist,
        &"clippedHighlights".into(),
        &JsValue::from(frame.histogram.clipped_highlights),
    )?;
    Reflect::set(
        &hist,
        &"clippedShadows".into(),
        &JsValue::from(frame.histogram.clipped_shadows),
    )?;
    Reflect::set(&obj, &"histogram".into(), &hist.into())?;
    Ok(obj.into())
}

fn u32_vec_to_js(values: &[u32]) -> JsValue {
    let arr = Array::new_with_length(values.len() as u32);
    for (i, &v) in values.iter().enumerate() {
        arr.set(i as u32, JsValue::from(v));
    }
    arr.into()
}

fn to_json_string<T: Serialize>(value: &T) -> Result<String, JsValue> {
    serde_json::to_string(value)
        .map_err(|e| JsValue::from_str(&format!("Serialization error: {e}")))
}

fn js_err(err: anyhow::Error) -> JsValue {
    JsValue::from_str(&format!("{err:#}"))
}

fn now_ms() -> f64 {
    js_sys::Date::now()
}
