//! The library's features are additive: code an app writes against one
//! build of the library still compiles when another crate in the app's build
//! turns more features on.
//!
//! This file is that app's code. It is a crate of its own, so the library's
//! `#[non_exhaustive]` binds it as it binds an app. `make check` and CI's
//! "Lint and test" job run it with no features, the default ones, `ai-denoise`
//! and the three `gpu-*` together, and check it with `edit`, `export` and
//! `ai-denoise` each alone and each `gpu-*` beside the default ones; every
//! feature at once is reached where the desktop app joins the build (it turns
//! them all on), by `cargo clippy --workspace` and CI's workspace test jobs.
//! A `gpu-*` feature without the default ones is not built. Each part uses only what
//! its features give, and in the most exhaustive form an app may write, an
//! exhaustive `match` or a struct pattern without `..`; a variant or field
//! that a feature added would make these fail to compile in that build. Such
//! a type is `#[non_exhaustive]` instead, and is written here in the form
//! that stays valid whatever is turned on.
//!
//! The forms that `#[non_exhaustive]` refuses (a request written as a literal,
//! an exhaustive match on a GPU backend) are refused in every build, so an
//! app can't come to depend on them; their doctests (`compile_fail`) hold
//! that, `GpuBackend`'s only in a build with a `gpu-*` feature (CI's workspace
//! test jobs), as its item exists only there.
use rawmakase_core::{
    CacheLimits, CameraDefault, Context, Decode, DecodeStats, DefaultChoice, Error, Image, Photo,
    Rendered, View,
};
use std::panic::{RefUnwindSafe, UnwindSafe};

/// A handle an app shares between threads, and holds across `catch_unwind`.
fn shared<T: Send + Sync + UnwindSafe + RefUnwindSafe>() {}

/// What every build has.
#[test]
fn the_base_is_the_same_with_every_feature() {
    let decode = |d: Decode| match d {
        Decode::Half => 0,
        Decode::Full => 1,
    };
    let view = |v: View| match v {
        View::Full => 0,
        View::Fit(edge) => edge,
        View::Region([_, _, w, _]) => w,
    };
    let choice = |c: &DefaultChoice| match c {
        DefaultChoice::Adobe => 0,
        DefaultChoice::CameraSettings => 1,
        DefaultChoice::Rawmakase => 2,
        DefaultChoice::Preset { id, name } => id.len() + name.len(),
        DefaultChoice::Profile { name, uuid } => name.len() + uuid.as_ref().map_or(0, String::len),
    };
    let _rendered = |r: Rendered| match r {
        Rendered::Frame { tag, frame, took } => (tag, frame.width(), took),
        Rendered::Failed { tag, error } => {
            (tag, error.to_string().len() as u32, Default::default())
        }
    };
    let CameraDefault { camera, choice: c } = CameraDefault {
        camera: "Camera".into(),
        choice: DefaultChoice::Adobe,
    };
    let CacheLimits {
        decoded,
        ai_denoise,
    } = CacheLimits::default();
    let _stats = |s: DecodeStats| {
        let DecodeStats {
            width,
            height,
            scale,
            reduced,
            highest_level,
            clipped_samples,
        } = s;
        (
            width,
            height,
            scale,
            reduced,
            highest_level,
            clipped_samples,
        )
    };
    assert_eq!(decode(Decode::Full) + view(View::Fit(2)), 3);
    assert_eq!((camera.as_str(), choice(&c)), ("Camera", 0));
    assert!(decoded > 0 && ai_denoise > 0);
    // A context built from what every build's builder has.
    let ctx = Context::builder().keep_decodes(false).build().unwrap();
    assert!(ctx.data_dirs().is_empty());
    shared::<Context>();
    shared::<Photo>();
    shared::<Image>();
    shared::<Error>();
    assert_eq!(
        std::panic::catch_unwind(|| ctx.data_dirs().len()).unwrap(),
        0
    );
}

/// What the `edit` feature gives holds the context, and is as safe to share.
#[cfg(feature = "edit")]
#[test]
fn the_editor_is_shared_the_same_with_every_feature() {
    use rawmakase_core::{Closed, Current, Editor, Opened, Renders, Snapshot};
    shared::<Editor>();
    shared::<Snapshot>();
    shared::<Opened>();
    shared::<Closed>();
    shared::<Current<'static>>();
    shared::<Renders>();
}

/// What the `export` feature gives, as `ai-denoise` and the GPU leave it.
#[cfg(feature = "export")]
#[test]
fn an_export_request_is_written_the_same_with_every_feature() {
    use rawmakase_core::{Existing, ExportRequest, ExportSettings};

    // A request is made by its constructor and changed in place: it holds
    // more with `ai-denoise`, so it is never a literal.
    let mut request = ExportRequest::new("out.jpg");
    request.existing = Existing::Replace;
    request.settings.quality = 80;
    let replaces = |e: &Existing| match e {
        Existing::Refuse => false,
        Existing::Replace => true,
    };
    assert!(replaces(&request.existing));
    assert_eq!(request.target, std::path::Path::new("out.jpg"));
    let ExportSettings {
        color_space: _,
        hdr: _,
        sdr_rendition: _,
        quality,
        jxl_lossy: _,
        size_limit: _,
        long_edge: _,
        ppi: _,
        include: _,
        capture: _,
        develop: _,
        location: _,
        remove_location: _,
    } = request.settings;
    assert_eq!(quality, 80);
    shared::<ExportRequest>();
    shared::<ExportSettings>();
}

/// What a `gpu-*` feature gives, as another backend's feature leaves it.
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
#[test]
fn the_gpu_is_chosen_the_same_with_every_backend() {
    use rawmakase_core::{Gpu, GpuBackend, GpuOptions};

    // A backend is matched with a `_` arm: another crate may turn on one
    // this code doesn't name.
    let named = |b: GpuBackend| match b {
        #[cfg(feature = "gpu-metal")]
        GpuBackend::Metal => "Metal",
        _ => "another",
    };
    assert!(GpuBackend::ALL.iter().all(|&b| !named(b).is_empty()));
    let GpuOptions {
        backends,
        flags: _,
        power_preference: _,
        dxc_dir,
    } = GpuOptions::default();
    assert_eq!(backends, GpuBackend::ALL);
    assert!(dxc_dir.is_none());
    let on = |g: &Gpu| match g {
        Gpu::Off => false,
        Gpu::Open(_) => true,
    };
    assert!(on(&Gpu::default()));
    let _ctx = Context::builder().gpu(Gpu::Off).build().unwrap();
}

/// What `ai-denoise` gives: a request is given its service by a method, not a
/// field, so the request above is written the same with it or without it.
#[cfg(feature = "ai-denoise")]
#[test]
fn ai_denoise_joins_a_request_through_a_method() {
    use rawmakase_core::{AiDenoise, ExportRequest};

    let ctx = Context::builder().build().unwrap();
    let mut request = ExportRequest::new("out.jpg");
    request.set_ai_denoise(Some(ctx.ai_denoise()));
    assert_ne!(request, ExportRequest::new("out.jpg"));
    request.set_ai_denoise(None);
    assert_eq!(request, ExportRequest::new("out.jpg"));
    shared::<AiDenoise>();
}

/// What `ai-upscale` gives: a request is given its service by a method, not a
/// field, so the request above is written the same with it or without it.
#[cfg(feature = "ai-upscale")]
#[test]
fn ai_upscale_joins_a_request_through_a_method() {
    use rawmakase_core::{AiUpscale, ExportRequest};

    let ctx = Context::builder().build().unwrap();
    let mut request = ExportRequest::new("out.jpg");
    request.set_ai_upscale(Some(ctx.ai_upscale()));
    assert_ne!(request, ExportRequest::new("out.jpg"));
    request.set_ai_upscale(None);
    assert_eq!(request, ExportRequest::new("out.jpg"));
    shared::<AiUpscale>();
}
