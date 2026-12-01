//! Drawing what ImageIO decodes, on Apple's systems, for the decoders that
//! use it: a HEIC's (`heic::imageio`).
//!
//! ImageIO decodes lazily, when the image is drawn, and a decode that fails
//! then (its decoding service unreachable, say, as in a sandbox) draws
//! nothing: the photo would come out black, not as an error. So an image is
//! decoded when it is made, and drawn small onto black and onto white first
//! ([`drawn`]): an image drawn shows the same on both (where it is opaque), one
//! not drawn shows the background, and is an error. An image transparent
//! everywhere shows the background too, so one with alpha that shows nothing
//! is taken as drawn when its decoded pixels are there to read.
// Every unsafe operation here crosses into a C API: each one says why it is
// sound.
#![deny(clippy::undocumented_unsafe_blocks)]
use anyhow::{Result, anyhow};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGImage, CGImageAlphaInfo,
    kCGColorSpaceSRGB,
};

/// The system a failure names: the one whose ImageIO decoded the file.
pub(super) const SYSTEM: &str = if cfg!(target_os = "macos") {
    "macOS"
} else {
    "The system"
};

/// Whether `image` draws: drawn 16 × 16 onto black and onto white, an opaque
/// image comes out the same on both, and one with alpha isn't the background
/// everywhere, or, transparent, has its decoded pixels. The edge pixels,
/// which smoothing may blend with the background, are not compared.
pub(super) fn drawn(image: &CGImage) -> Result<bool> {
    const SIDE: usize = 16;
    // SAFETY: a constant CoreGraphics defines.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .ok_or_else(|| anyhow!("{SYSTEM} can't make an sRGB color space"))?;
    let draw = |background: u8| -> Result<Vec<u8>> {
        let mut rgbx = vec![background; SIDE * SIDE * 4];
        // SAFETY: `rgbx` holds SIDE rows of SIDE * 4 bytes, outlives the
        // context, and nothing else uses it while the context draws.
        let context = unsafe {
            CGBitmapContextCreate(
                rgbx.as_mut_ptr().cast(),
                SIDE,
                SIDE,
                8,
                SIDE * 4,
                Some(&space),
                CGImageAlphaInfo::NoneSkipLast.0,
            )
        }
        .ok_or_else(|| anyhow!("{SYSTEM} could not decode the HEIF image"))?;
        let side = SIDE as f64;
        CGContext::draw_image(
            Some(&context),
            CGRect::new(CGPoint::new(0., 0.), CGSize::new(side, side)),
            Some(image),
        );
        drop(context);
        Ok(rgbx)
    };
    let (black, white) = (draw(0)?, draw(255)?);
    let rgb = |pixels: &[u8]| -> Vec<[u8; 3]> {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                (1..SIDE - 1).contains(&(i % SIDE)) && (1..SIDE - 1).contains(&(i / SIDE))
            })
            .map(|(_, p)| [p[0], p[1], p[2]])
            .collect()
    };
    let (black, white) = (rgb(&black), rgb(&white));
    let alpha = CGImage::alpha_info(Some(image));
    let opaque = matches!(
        alpha,
        CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipLast | CGImageAlphaInfo::NoneSkipFirst
    );
    Ok(if opaque {
        black == white
    } else {
        black
            .iter()
            .zip(&white)
            .any(|(b, w)| *b != [0; 3] || *w != [255; 3])
            || decoded(image)
    })
}

/// Whether `image`'s decoded pixels are there to read: all its rows, from its
/// data provider.
fn decoded(image: &CGImage) -> bool {
    let size = CGImage::bytes_per_row(Some(image)).checked_mul(CGImage::height(Some(image)));
    CGImage::data_provider(Some(image))
        .and_then(|provider| CGDataProvider::data(Some(&provider)))
        .is_some_and(|data| size.is_some_and(|size| size > 0 && data.length() as usize >= size))
}
