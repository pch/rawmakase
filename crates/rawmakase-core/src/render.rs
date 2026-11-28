//! Rendering an image with a recipe, as a view of an editor shows it: the
//! whole photo at a size, or a region at 100%, with a reduced draft first when
//! the full frame will be slow. On the CPU, or with a `gpu-*` feature on the
//! context's GPU: as pixels, or as a texture on the app's own device.
use crate::{Context, Error, Image, Recipe, Result};
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop::draft::{Drafts, draft_edge};
use rawmakase_engine::develop::quality::Output;
use rawmakase_engine::develop::{PreviewRenderer, gpu};
use rawmakase_model::camera_data::CameraImage;
use rawmakase_model::rendered::{Rendered, unit_to_u8};
use rayon::prelude::*;
use std::sync::{Arc, Weak};
use std::time::Instant;

/// What part of a photo a render shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The whole photo, its long edge at most this many pixels; 0 for full
    /// size.
    Fit(u32),
    /// A region at 100%: `[x, y, width, height]` in the pixels of the photo
    /// rendered in full ([`Image::output_size`]).
    Region([u32; 4]),
}

/// Rendered pixels: encoded sRGB, rows from the top. A frame rendered on the
/// GPU is finished there and holds 8-bit values; one rendered on the CPU holds
/// floats.
pub struct Frame {
    pixels: Pixels,
    view: View,
    draft: bool,
    gpu: bool,
}

/// A frame's pixels, as the renderer made them.
enum Pixels {
    /// From the CPU's finishing, in floats.
    Float(Rendered),
    /// Finished on the GPU and read back as 8-bit RGBA, opaque.
    #[cfg_attr(
        not(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12")),
        allow(dead_code)
    )]
    Rgba8 {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

impl Frame {
    fn new(pixels: Pixels, view: View, draft: bool, gpu: bool) -> Self {
        Self {
            pixels,
            view,
            draft,
            gpu,
        }
    }

    /// The frame's width in pixels.
    pub fn width(&self) -> u32 {
        match &self.pixels {
            Pixels::Float(r) => r.width,
            Pixels::Rgba8 { width, .. } => *width,
        }
    }

    /// The frame's height in pixels.
    pub fn height(&self) -> u32 {
        match &self.pixels {
            Pixels::Float(r) => r.height,
            Pixels::Rgba8 { height, .. } => *height,
        }
    }

    /// Whether the GPU rendered it, wholly or in part. A recipe the GPU port
    /// doesn't cover renders on the CPU, and so does a renderer once the GPU
    /// reported an error to it; a frame too large for the device's textures is
    /// finished on the CPU, and developed on the GPU only when its samples fit
    /// the device's buffers. A device
    /// lost or destroyed is not recovered: renders on it fail, and today may
    /// panic in wgpu, so an app that loses its device makes a new context.
    pub fn on_gpu(&self) -> bool {
        self.gpu
    }

    /// The view it shows. A region's draft is smaller than the region, and is
    /// stretched over it.
    pub fn view(&self) -> View {
        self.view
    }

    /// Whether this is a reduced draft, which the view's full frame follows.
    pub fn is_draft(&self) -> bool {
        self.draft
    }

    /// The pixels as 8-bit RGBA, opaque: what a canvas or a texture takes.
    pub fn rgba8(&self) -> Vec<u8> {
        let rendered = match &self.pixels {
            Pixels::Float(r) => r,
            Pixels::Rgba8 { rgba, .. } => return rgba.clone(),
        };
        let mut out = vec![255; rendered.pixels.len() * 4];
        // Rows of a megapixel frame convert in a millisecond or two across
        // cores, and in several on one.
        out.par_chunks_mut(4 * 4096)
            .zip(rendered.pixels.par_chunks(4096))
            .for_each(|(out, pixels)| {
                for (out, pixel) in out.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
                    out[0] = unit_to_u8(pixel[0]);
                    out[1] = unit_to_u8(pixel[1]);
                    out[2] = unit_to_u8(pixel[2]);
                }
            });
        out
    }

    /// The pixels as 8-bit RGBA, opaque, without a copy.
    pub fn into_rgba8(self) -> Vec<u8> {
        match self.pixels {
            Pixels::Rgba8 { rgba, .. } => rgba,
            Pixels::Float(_) => self.rgba8(),
        }
    }

    /// The pixels as 8-bit RGB.
    pub fn rgb8(&self) -> Vec<u8> {
        match &self.pixels {
            Pixels::Float(r) => r.rgb8(),
            Pixels::Rgba8 { rgba, .. } => (rgba.as_chunks::<4>().0.iter())
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect(),
        }
    }

    /// The pixels as 16-bit RGB. A frame finished on the GPU has 8-bit
    /// values, which this widens.
    pub fn rgb16(&self) -> Vec<u16> {
        match &self.pixels {
            Pixels::Float(r) => r.rgb16(),
            Pixels::Rgba8 { rgba, .. } => (rgba.as_chunks::<4>().0.iter())
                .flat_map(|p| [p[0], p[1], p[2]].map(|v| u16::from(v) * 257))
                .collect(),
        }
    }
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("view", &self.view)
            .field("draft", &self.draft)
            .field("on_gpu", &self.gpu)
            .finish_non_exhaustive()
    }
}

/// A renderer for one view of a photo being edited: on the context's GPU when
/// it has one (a `gpu-*` feature, `ContextBuilder::gpu`),
/// and on the CPU otherwise, or for what the GPU doesn't render.
///
/// It keeps what makes the next render of the same photo fast: the photo
/// reduced for Fit sizes, the stages an edit did not change, on the GPU the
/// photo kept on the device, and how long its last full frames took, which
/// says whether a draft is due ([`Renderer::draft_due`]): the desktop's rule.
/// It belongs to the thread that renders, and one photo at a time. Made by
/// [`Context::renderer`].
///
/// A frame asked for as pixels ([`Renderer::render`]) is finished on the GPU
/// and read back as 8-bit RGBA; with the app's own device it can be a texture
/// there instead (`Renderer::present`).
///
/// It doesn't run AI Denoise yet: a recipe with it on renders as if it were
/// off, where [`Context::export`](crate::Context) refuses it.
pub struct Renderer {
    preview: PreviewRenderer,
    fit: Drafts,
    region: Drafts,
    /// The image and view of the last full frame, without keeping the image.
    last: Option<(Weak<CameraImage>, View)>,
    /// The device, when the renderer has the GPU.
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    gpu: Option<crate::gpu::Device>,
    /// Textures of the presented frames, kept while an app holds the frame,
    /// which are never written again until it lets the frame go.
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    shown: Vec<(wgpu::Texture, Weak<()>)>,
}

impl Context {
    /// A renderer, to be kept by the thread that renders and used for every
    /// frame of a view.
    ///
    /// With the context's GPU, its first renderer opens the context's own
    /// device (`Gpu::Open`), and each renderer compiles
    /// its shaders as it first needs them.
    pub fn renderer(&self) -> Renderer {
        #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
        let renderer = Renderer::on(self.gpu_device());
        #[cfg(not(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12")))]
        let renderer = Renderer::on_the_cpu();
        renderer
    }

    /// Renders `image` with `recipe` once, keeping nothing: a thumbnail, a
    /// preview of a photo not being edited. On the CPU, with or without the
    /// context's GPU: a renderer on the GPU compiles its shaders for its first
    /// frame, which made a one-off frame slower there (42 ms at 512 pixels on a
    /// Radeon 780M, against 29 ms on the CPU). An editor, or an app that
    /// renders many thumbnails on one thread, keeps a [`Renderer`], which
    /// renders on the GPU.
    pub fn render(
        &self,
        image: &Image,
        recipe: &Recipe,
        view: View,
        cancel: Cancel<'_>,
    ) -> Result<Frame> {
        Renderer::on_the_cpu().render(image, recipe, view, cancel)
    }
}

impl Renderer {
    /// A renderer on the CPU alone.
    fn on_the_cpu() -> Self {
        Self {
            preview: PreviewRenderer::default(),
            fit: Drafts::default(),
            region: Drafts::default(),
            last: None,
            #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
            gpu: None,
            #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
            shown: Vec::new(),
        }
    }

    /// A renderer on `gpu`, or on the CPU without one.
    #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
    fn on(gpu: Option<crate::gpu::Device>) -> Self {
        let Some(device) = gpu else {
            return Self::on_the_cpu();
        };
        let processor = rawmakase_engine::develop::gpu::Processor::with_device(
            device.device.clone(),
            device.queue.clone(),
            &device.adapter,
        );
        Self {
            preview: PreviewRenderer::with_processor(processor),
            gpu: Some(device),
            ..Self::on_the_cpu()
        }
    }
}

impl Renderer {
    /// Whether the next frame of `view` should be preceded by a reduced draft
    /// ([`Renderer::render_draft`]), and its size: while the view already
    /// shown is edited, unless its last full frame was quick, and for the
    /// whole photo only when it is large. A new photo or view goes straight to
    /// its full frame. A whole photo's draft is given as its own size; a
    /// region's as the region's, which it covers at half resolution or less.
    pub fn draft_due(&self, image: &Image, recipe: &Recipe, view: View) -> Option<(u32, u32)> {
        let editing = self.last.as_ref().is_some_and(|(shown, at)| {
            std::ptr::eq(shown.as_ptr(), Arc::as_ptr(image.camera()))
                && match (at, view) {
                    (View::Fit(a), View::Fit(b)) => *a == b,
                    (View::Region(_), View::Region(_)) => true,
                    _ => false,
                }
        });
        match view {
            View::Fit(edge) => {
                if !self.fit.wanted(editing) {
                    return None;
                }
                // An invalid recipe has no draft: its render says why.
                let (w, h) = image.size_at(recipe, edge).ok()?;
                let reduced = draft_edge(w, h)?;
                image.size_at(recipe, reduced).ok()
            }
            View::Region([_, _, w, h]) => self.region.wanted(editing).then_some((w, h)),
        }
    }

    /// Renders the reduced draft of `view`: the whole photo at the draft's
    /// size, or the region at half resolution or less, which the caller
    /// stretches over it. Shown until the full frame comes. A whole photo
    /// small enough to need no draft is rendered at its size, and is no
    /// draft.
    pub fn render_draft(
        &mut self,
        image: &Image,
        recipe: &Recipe,
        view: View,
        cancel: Cancel<'_>,
    ) -> Result<Frame> {
        recipe.validate()?;
        let (part, draft) = Part::draft(image, recipe, view)?;
        let (pixels, gpu) = self.pixels(image, recipe, part, cancel)?;
        Ok(Frame::new(pixels, view, draft, gpu))
    }

    /// Renders `view` of `image` with `recipe`. A whole photo takes from a few
    /// milliseconds to a few tenths of a second with its size; the first render
    /// of a photo also reduces it.
    ///
    /// Errors: [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a recipe
    /// that does not validate, and
    /// [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled) once `cancel` is
    /// set, which a caller drops without showing.
    pub fn render(
        &mut self,
        image: &Image,
        recipe: &Recipe,
        view: View,
        cancel: Cancel<'_>,
    ) -> Result<Frame> {
        recipe.validate()?;
        let started = Instant::now();
        let (pixels, gpu) = self.pixels(image, recipe, Part::full(view), cancel)?;
        self.rendered(image, view, started);
        Ok(Frame::new(pixels, view, false, gpu))
    }

    /// Records a full frame of `view` started at `started`, which the draft
    /// rule reads.
    fn rendered(&mut self, image: &Image, view: View, started: Instant) {
        // A frame read back is finished when it returns; turning it into RGBA
        // is the caller's, and quick.
        let drafts = match view {
            View::Fit(_) => &mut self.fit,
            View::Region(_) => &mut self.region,
        };
        drafts.rendered(started.elapsed(), true);
        self.last = Some((Arc::downgrade(image.camera()), view));
    }

    /// What the engine renders `part` as: pixels, or with a `display` a frame
    /// on the GPU, presented when the GPU renders it.
    fn output(
        &mut self,
        image: &Image,
        recipe: &Recipe,
        part: Part,
        display: Option<&gpu::Display>,
        cancel: Cancel<'_>,
    ) -> Result<Output> {
        let (camera, recipe) = (image.camera(), &recipe.0);
        match part {
            Part::View { max_edge, region } => self
                .preview
                .render_to(camera, recipe, max_edge, region, cancel, display),
            Part::RegionDraft(region) => self
                .preview
                .render_region_preview_to(camera, recipe, region, cancel, display),
        }
        .map_err(Error::of)
    }

    /// `part` as pixels, and whether the GPU rendered it: finished on the GPU
    /// and read back as 8-bit when it can be, measured several times faster
    /// than its floats read back and finished on the CPU
    /// (`docs/embedding-plan.md`, step 7).
    fn pixels(
        &mut self,
        image: &Image,
        recipe: &Recipe,
        part: Part,
        cancel: Cancel<'_>,
    ) -> Result<(Pixels, bool)> {
        #[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
        if self.preview.gpu().is_some() {
            let display = display(part, true, self.drawn());
            return match self.output(image, recipe, part, Some(&display), cancel)? {
                Output::Frame(frame) => {
                    let (width, height, rgba) = frame.pixels.ok_or_else(|| {
                        Error::new(crate::ErrorKind::Other, "The GPU gave back no pixels")
                    })?;
                    Ok((
                        Pixels::Rgba8 {
                            width,
                            height,
                            rgba,
                        },
                        true,
                    ))
                }
                Output::Pixels(rendered) => Ok((Pixels::Float(rendered), self.preview.used_gpu())),
                Output::Hdr(_) => unreachable!("an HDR master is never asked for"),
            };
        }
        let rendered = self.output(image, recipe, part, None, cancel)?.pixels();
        Ok((Pixels::Float(rendered), self.preview.used_gpu()))
    }
}

/// What of a photo the engine renders for a view.
#[derive(Clone, Copy)]
enum Part {
    /// The whole photo within `max_edge` (0 for full size), or a region at
    /// 100%.
    View {
        max_edge: u32,
        region: Option<[u32; 4]>,
    },
    /// A region's reduced draft.
    RegionDraft([u32; 4]),
}

impl Part {
    fn full(view: View) -> Self {
        match view {
            View::Fit(max_edge) => Part::View {
                max_edge,
                region: None,
            },
            View::Region(region) => Part::View {
                max_edge: 0,
                region: Some(region),
            },
        }
    }

    /// The draft of `view`, and whether it is one: a whole photo small enough
    /// to need none is rendered at its size.
    fn draft(image: &Image, recipe: &Recipe, view: View) -> Result<(Self, bool)> {
        Ok(match view {
            View::Fit(edge) => {
                let (w, h) = image.size_at(recipe, edge)?;
                let reduced = draft_edge(w, h);
                let part = Part::View {
                    max_edge: reduced.unwrap_or(edge),
                    region: None,
                };
                (part, reduced.is_some())
            }
            View::Region(region) => (Part::RegionDraft(region), true),
        })
    }
}

/// How a frame of `part` is presented: no overlay or monitor profile, read
/// back as pixels or not, never into a texture in `drawn`.
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
fn display(part: Part, pixels: bool, drawn: Vec<wgpu::Texture>) -> gpu::Display {
    gpu::Display {
        slot: match part {
            Part::View { region: None, .. } => gpu::Slot::Whole,
            _ => gpu::Slot::Region,
        },
        clipping: rawmakase_model::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        samples: false,
        pixels,
        drawn,
    }
}

/// A frame presented on the app's own device: a texture it draws.
///
/// The texture is `Rgba8Unorm` and holds encoded sRGB, opaque, as a frame's
/// pixels do: it is drawn as it is, without decoding. It can be sampled
/// (`TEXTURE_BINDING`) and copied from (`COPY_SRC`). The renderer never writes
/// into it again while the frame is held: an app drops a frame once it no
/// longer draws it, and the renderer reuses its texture after that.
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
pub struct Presented {
    texture: wgpu::Texture,
    view: View,
    draft: bool,
    gpu: bool,
    /// Alive while the app holds the frame; the renderer keeps it weakly.
    _held: Arc<()>,
}

#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
impl Presented {
    /// The texture, on the app's device.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// The frame's width in pixels.
    pub fn width(&self) -> u32 {
        self.texture.width()
    }

    /// The frame's height in pixels.
    pub fn height(&self) -> u32 {
        self.texture.height()
    }

    /// The view it shows. A region's draft is smaller than the region, and is
    /// stretched over it.
    pub fn view(&self) -> View {
        self.view
    }

    /// Whether this is a reduced draft, which the view's full frame follows.
    pub fn is_draft(&self) -> bool {
        self.draft
    }

    /// Whether the GPU rendered it, wholly or in part; one rendered on the CPU
    /// is uploaded into the texture.
    pub fn on_gpu(&self) -> bool {
        self.gpu
    }
}

#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
impl std::fmt::Debug for Presented {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Presented")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("view", &self.view)
            .field("draft", &self.draft)
            .field("on_gpu", &self.gpu)
            .finish_non_exhaustive()
    }
}

/// Frames as textures on the app's own device.
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
impl Renderer {
    /// Renders `view` as [`Renderer::render`] does, into a texture on the
    /// app's own device ([`Gpu::Device`](crate::Gpu::Device)), to draw. What
    /// the GPU doesn't render is rendered on the CPU and uploaded.
    ///
    /// Errors: as [`Renderer::render`]'s, and
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported) when the
    /// context's GPU isn't the app's device, or the frame is larger than its
    /// textures may be (which [`Renderer::render`] gives as pixels).
    pub fn present(
        &mut self,
        image: &Image,
        recipe: &Recipe,
        view: View,
        cancel: Cancel<'_>,
    ) -> Result<Presented> {
        recipe.validate()?;
        let started = Instant::now();
        let presented = self.presented(image, recipe, Part::full(view), view, false, cancel)?;
        self.rendered(image, view, started);
        Ok(presented)
    }

    /// [`Renderer::render_draft`] into a texture on the app's own device, as
    /// [`Renderer::present`] renders the frame.
    pub fn present_draft(
        &mut self,
        image: &Image,
        recipe: &Recipe,
        view: View,
        cancel: Cancel<'_>,
    ) -> Result<Presented> {
        recipe.validate()?;
        let (part, draft) = Part::draft(image, recipe, view)?;
        self.presented(image, recipe, part, view, draft, cancel)
    }

    fn presented(
        &mut self,
        image: &Image,
        recipe: &Recipe,
        part: Part,
        view: View,
        draft: bool,
        cancel: Cancel<'_>,
    ) -> Result<Presented> {
        let device = (self.gpu.as_ref())
            .filter(|d| d.apps)
            .cloned()
            .ok_or_else(crate::gpu::not_apps)?;
        if self.preview.gpu().is_some() {
            let display = display(part, false, self.drawn());
            match self.output(image, recipe, part, Some(&display), cancel)? {
                Output::Frame(frame) => {
                    let held = Arc::new(());
                    self.shown
                        .push((frame.texture.clone(), Arc::downgrade(&held)));
                    return Ok(Presented {
                        texture: frame.texture,
                        view,
                        draft,
                        gpu: true,
                        _held: held,
                    });
                }
                Output::Pixels(rendered) => {
                    let gpu = self.preview.used_gpu();
                    return upload(
                        &device,
                        Frame::new(Pixels::Float(rendered), view, draft, gpu),
                    );
                }
                Output::Hdr(_) => unreachable!("an HDR master is never asked for"),
            }
        }
        let (pixels, gpu) = self.pixels(image, recipe, part, cancel)?;
        upload(&device, Frame::new(pixels, view, draft, gpu))
    }

    /// The textures of the frames an app still holds, which no render may write
    /// into, whether it presents or reads back; those let go are forgotten.
    fn drawn(&mut self) -> Vec<wgpu::Texture> {
        self.shown.retain(|(_, held)| held.strong_count() > 0);
        self.shown.iter().map(|(t, _)| t.clone()).collect()
    }
}

/// `frame` in a texture of its own on `device`, or why it can't be: larger than
/// the device's textures ([`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported)),
/// or the device failing.
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
fn upload(device: &crate::gpu::Device, frame: Frame) -> Result<Presented> {
    let (width, height, view, draft, gpu) = (
        frame.width(),
        frame.height(),
        frame.view,
        frame.draft,
        frame.gpu,
    );
    let largest = device.device.limits().max_texture_dimension_2d;
    if width.max(height) > largest {
        return Err(Error::new(
            crate::ErrorKind::Unsupported,
            format!(
                "A {width} × {height} frame is larger than this GPU's textures ({largest} pixels)"
            ),
        ));
    }
    let texture = gpu::upload_rgba(
        &device.device,
        &device.queue,
        width,
        height,
        &frame.into_rgba8(),
    )
    .map_err(Error::of)?;
    Ok(Presented {
        texture,
        view,
        draft,
        gpu,
        _held: Arc::new(()),
    })
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer").finish_non_exhaustive()
    }
}
