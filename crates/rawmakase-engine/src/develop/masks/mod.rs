//! Lightroom's Masking panel: masks built from brush, gradient and range components,
//! each with its own local adjustment.
//!
//! Positions are in image space (see [`crate::model::image_frame::ImageFrame`]): normalised to the
//! oriented photo before lens correction, Transform, crop and straightening, so masks
//! stay on the photo when those change. Sizes are fractions of the long edge. The masks
//! themselves are [`crate::model::masks`]'s; this module renders their weights.
use rawmakase_cancel::Cancel;
mod brush;
mod eval;
pub(crate) mod local;
mod range;

pub use brush::LiveStroke;
pub(crate) use eval::{MaskWeights, RasterCache, Selection, Weigher};
pub(crate) use local::{LocalDelta, LocalMath};
pub use range::{area_luminance, area_sample, oklab};

/// Weights (0–1) of mask `index` over a rendered preview, for the mask overlay. `out`
/// is the render: the whole photo at its own size, or `region` of the full-size
/// output. Range components read `out`'s colors. `None` when the mask does not exist
/// or has no components.
pub fn overlay_weights(
    image: &crate::camera_data::CameraImage,
    recipe: &crate::model::recipe::Recipe,
    index: usize,
    out: &crate::rendered::Rendered,
    region: Option<[u32; 4]>,
) -> Option<Vec<f32>> {
    recipe
        .masks
        .get(index)
        .filter(|m| !m.components.is_empty())?;
    let mut g = crate::develop::Geometry::new(image, recipe, 0);
    let region = match region {
        Some(r) if r[2] == out.width && r[3] == out.height => r,
        Some(_) => return None,
        None => {
            // The Fit render's pixels cover the whole output at its own size.
            (g.width, g.height) = (out.width, out.height);
            [0, 0, out.width, out.height]
        }
    };
    let weigher = Weigher::new(image, &recipe.masks, Selection::One(index));
    let w = weigher.weights(image, recipe, &g, region, Some(out));
    Some(w.data.iter().map(|v| *v as f32 / 255.).collect())
}

/// Version of [`selection_input`]'s policy; part of what a generated selection records.
pub const SELECTION_INPUT_VERSION: u32 = 1;

/// The longest side, in pixels, of the image [`selection_input`] gives a
/// selection model. The networks look at about 1024; more only makes the
/// stored raster larger. Two programs record the same identity for one
/// request only when they render the photo alike, at this size and
/// [`SELECTION_INPUT_VERSION`].
pub const SELECTION_INPUT_EDGE: u32 = 1280;

/// What a selection was asked to find, part of its raster's identity
/// ([`selection_input_identity`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SelectionAsked<'a> {
    /// Found from the photo alone, as Select Subject and Select Sky do.
    Auto,
    /// A prompt: clicks in the order they were made, and a box
    /// (`[left, top, right, bottom]`), as fractions of the image frame.
    Prompt {
        clicks: &'a [PromptClick],
        bounds: Option<[f32; 4]>,
    },
}

/// One click of a [`SelectionAsked::Prompt`]: where, as fractions of the
/// image frame's width and height, and whether it adds what is under it
/// (`true`) or takes it away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PromptClick {
    pub x: f32,
    pub y: f32,
    pub positive: bool,
}

/// What a selection was asked, as the text its raster's identity is made
/// from: `auto`, or `prompt` and each click and the box, each value rounded
/// to four places (`-0.0` reads `-0.0000`). Saved masks record identities made
/// from it, so it never changes form.
fn selection_input_text(asked: SelectionAsked<'_>) -> String {
    match asked {
        SelectionAsked::Auto => "auto".to_owned(),
        SelectionAsked::Prompt { clicks, bounds } => {
            let mut text = "prompt".to_owned();
            for c in clicks {
                text.push_str(&format!("|{:.4},{:.4},{}", c.x, c.y, c.positive));
            }
            if let Some([left, top, right, bottom]) = bounds {
                text.push_str(&format!("|[{left:.4}, {top:.4}, {right:.4}, {bottom:.4}]"));
            }
            text
        }
    }
}

/// The digest a selection's input image is known by: its size, its pixels
/// (8-bit RGB, rows packed, as [`selection_input_recipe`] renders them) and
/// [`SELECTION_INPUT_VERSION`]; 32 hex digits. Saved masks record it.
pub fn selection_image_key(width: u32, height: u32, rgb: &[u8]) -> String {
    use rawmakase_model::storage::{FNV_OFFSET, fnv1a};
    let header = [
        width.to_le_bytes(),
        height.to_le_bytes(),
        SELECTION_INPUT_VERSION.to_le_bytes(),
    ]
    .concat();
    let hash = |seed| fnv1a(fnv1a(seed, &header), rgb);
    format!("{:016x}{:016x}", hash(FNV_OFFSET), hash(0x84222325cbf29ce4))
}

/// What a selection's raster records as made from, so its provenance names
/// exactly what made it: the image ([`selection_image_key`]), what the
/// answer depends on besides the pixels (`model_key`, the model's and its
/// processing's identity), the `generator` asked (for the built-in
/// selections, [`FEATURE_SUBJECT`](crate::model::masks::FEATURE_SUBJECT) and
/// [`FEATURE_SKY`](crate::model::masks::FEATURE_SKY)), and what it was
/// `asked`; 16 hex digits. Saved values are only read, never computed again.
pub fn selection_input_identity(
    image_key: &str,
    model_key: &str,
    generator: &str,
    asked: SelectionAsked<'_>,
) -> String {
    let input = selection_input_text(asked);
    use rawmakase_model::storage::{FNV_OFFSET, fnv1a};
    let source = fnv1a(
        fnv1a(FNV_OFFSET, image_key.as_bytes()),
        model_key.as_bytes(),
    );
    let text = format!("{source:016x}|{generator}|{input}");
    format!("{:016x}", fnv1a(FNV_OFFSET, text.as_bytes()))
}

/// The settings a selection model sees the photo with: the camera's rendering
/// without the user's tone, color, profile or geometry, so one photo gives one input
/// however it is edited. Spot removal, red eye and Infrared Dust Removal stay, since
/// they change the content to select; lens distortion, crop, rotation and finishing do not, so the result
/// registers exactly with the image frame.
pub fn selection_input_recipe(user: &crate::model::recipe::Recipe) -> crate::model::recipe::Recipe {
    let mut r = crate::model::recipe::Recipe {
        lens_builtin: false,
        sharpening: 0.,
        camera_exposure: user.camera_exposure,
        retouch: user.retouch.clone(),
        red_eye: user.red_eye.clone(),
        infrared_dust: user.infrared_dust.clone(),
        ..Default::default()
    };
    // A switched-off Spot Removal or Red Eye renders nothing, here as in the edit.
    for panel in [
        crate::model::panels::Panel::SpotRemoval,
        crate::model::panels::Panel::RedEye,
    ] {
        r.panels.set(panel, user.panels.state(panel));
    }
    r
}

/// The photo as a selection model takes it: sRGB, oriented, over the camera's default
/// crop (the image frame), at most [`SELECTION_INPUT_EDGE`] pixels on the long side.
pub fn selection_input(
    image: &crate::camera_data::CameraImage,
    user: &crate::model::recipe::Recipe,
    cancel: Cancel<'_>,
) -> anyhow::Result<crate::rendered::Rendered> {
    let max_edge = SELECTION_INPUT_EDGE;
    let recipe = selection_input_recipe(user);
    // The model looks at about a megapixel: reduce the sensor image first, as Fit
    // does, instead of developing every pixel only to throw most of them away (a
    // scan's dust healed first, which the reduced copy can't be).
    let reduced = crate::develop::quality::healed_preview(image, &recipe, max_edge, cancel)?;
    crate::develop::render(&reduced, &recipe.checked()?, max_edge, cancel)
}

#[cfg(test)]
mod tests;
