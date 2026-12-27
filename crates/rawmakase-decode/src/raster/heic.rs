//! A HEIC (a HEIF of HEVC) still: our reading of its container
//! ([`rawmakase_interop::isobmff`]) here, its pixels decoded by the system's
//! HEVC decoder: ImageIO on Apple's systems (`imageio`), Windows Imaging
//! Component (`wic`), and elsewhere, as on Linux, the system's libheif
//! (`libheif`), opened when first needed. The header here says the size, crop, color and
//! orientation, and what Develop refuses.
//!
//! RAWmakase has no HEVC decoder of its own, as HEVC is patented. Without the
//! system's, the header is still read, so the photo is listed with its size
//! and metadata, and opening it says what to install.
//!
//! A phone's photo is a grid (`grid`) of tiles, 512×512 on an iPhone, each its
//! own HEVC picture. A clean aperture (`clap`) crops the picture, before its
//! rotation and mirror, the order MIAF requires.
//!
//! The color comes from the `colr` boxes of the image, or of its first tile
//! when the image has none of that kind (an iPhone's tiles carry the `nclx`):
//! an ICC profile, or one built from the CICP code points; a HEIC with neither
//! is taken as sRGB. The system decoder chooses the matrix and range itself.
//!
//! An HDR HEIC (PQ or HLG in its `nclx`, or in its ICC profile's `cicp` tag) opens as
//! an HDR edit where the system decoder gives back its signal as coded: ImageIO drawn
//! into the space it decoded into, and libheif, which converts by the matrix and
//! nothing else (docs/hdr.md#hdr-heic). [`heif::hdr_refusal`] says when it doesn't.
//! Alpha, depth maps and thumbnails are not shown; an alpha image, which a
//! system decoder decodes with the image, is held to the image's limits with it.
//! A Library thumbnail of an 8-bit SDR photo is ImageIO's, made at the
//! thumbnail's size from the image or from the file's own thumbnail where that
//! reaches it ([`HeicFile::reaching`]).
//!
//! With ImageIO and with libheif, a gain map ([`Map`]) makes the photo an HDR edit: an
//! ISO 21496-1 `tmap` item over the primary image and its map, or else Apple's own
//! auxiliary image (`urn:com:apple:photo:2020:aux:hdrgainmap`). The system decoder
//! decodes the map with the image. On Windows it is not read, and the photo opens as
//! its SDR base: Windows Imaging Component gives only Apple's map, resampled to the
//! image's size (docs/hdr.md#heic-gain-maps).
// Every unsafe operation here crosses into a C API: each one says why it is
// sound, and an unsafe function's body is no unsafe block of its own.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]
use super::heif::{self, Nclx};
use super::{Refused, Unsupported, gain_map, hevc};
use anyhow::{Result, anyhow, ensure};
use image::ImageDecoder;
use image::metadata::Orientation;
use rawmakase_interop::isobmff::{Heif, Property};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

#[cfg(target_vendor = "apple")]
mod imageio;
#[cfg(target_vendor = "apple")]
use imageio::{pixels, thumbnail};
#[cfg(windows)]
mod wic;
#[cfg(windows)]
use wic::pixels;
#[cfg(all(unix, not(target_vendor = "apple")))]
mod libheif;
#[cfg(all(unix, not(target_vendor = "apple")))]
use libheif::{pixels, thumbnail};
/// No decoder on this system.
#[cfg(not(any(unix, windows)))]
fn pixels(_: HeicFile) -> Result<Pixels> {
    anyhow::bail!("RAWmakase can't show HEIF images on this system")
}
/// Whether the system decoder decodes a file's own thumbnail: ImageIO does,
/// and libheif from 1.17 (`libheif::reads_thumbnails`, where libheif is the
/// decoder); WIC is asked for none ([`HeicFile::thumbnail_size`]).
pub(super) fn own_thumbnails_decode() -> bool {
    #[cfg(all(unix, not(target_vendor = "apple")))]
    return libheif::reads_thumbnails();
    #[cfg(not(all(unix, not(target_vendor = "apple"))))]
    true
}

/// No thumbnail decoded small: [`HeicFile::reaching`] asks for none here.
#[cfg(not(unix))]
fn thumbnail(_: &mut HeicFile, _: (u32, u32)) -> Result<Pixels> {
    anyhow::bail!("This system makes no HEIF thumbnails")
}

/// Whether this system can decode a HEIC's pixels, or what to install:
/// Apple's systems can; Windows' extensions are found only by decoding;
/// elsewhere, libheif with its HEVC decoder.
pub(super) fn decoder() -> std::result::Result<(), String> {
    #[cfg(all(unix, not(target_vendor = "apple")))]
    return libheif::available();
    #[cfg(any(target_vendor = "apple", windows))]
    return Ok(());
    #[cfg(not(any(unix, windows)))]
    Err("RAWmakase can't show HEIF images on this system".into())
}

/// Decoded pixels: `width` × `height` of interleaved RGB, 8-bit samples or
/// 16-bit ones (native endian), as [`HeicFile`]'s color type says, in the
/// color space its profile says: the whole picture, or (a system decoder
/// that crops by the `clap` itself) the clean aperture alone.
struct Pixels {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

/// How many thumbnails were made from the file's own, for tests.
#[cfg(all(test, unix))]
pub(super) static OWN_THUMBNAILS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// The most pixels decoded for an image, each of its tiles whole, as many as
/// `prepare` lets an image have.
const MAX_PIXELS: u64 = 150_000_000;

/// Whether pictures placed with `areas`, each the largest any of its SPS
/// codes, take no more than [`MAX_PIXELS`] decoded together.
fn coded_fits(areas: impl Iterator<Item = u128>) -> bool {
    areas.sum::<u128>() <= u128::from(MAX_PIXELS)
}

/// Whether pictures laid out as `layouts`, each tile decoded whole, take no
/// more than [`MAX_PIXELS`] together.
fn within_limit<'a>(layouts: impl IntoIterator<Item = &'a Layout>) -> bool {
    let area = |l: &Layout| l.tiles.len() as u128 * u128::from(l.tile.0) * u128::from(l.tile.1);
    layouts.into_iter().map(area).sum::<u128>() <= u128::from(MAX_PIXELS)
}

/// The `auxC` types of an alpha image, as libheif reads them: MPEG's, and
/// HEVC's own.
const ALPHA: [&str; 2] = [
    "urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
    "urn:mpeg:hevc:2015:auxid:1",
];

/// The alpha images of item `id`, which a system decoder decodes with it.
/// Its other auxiliary images, such as depth and gain maps, it does not.
fn alpha(heif: &Heif, id: u32) -> Vec<u32> {
    heif.describing(*b"auxl", id)
        .into_iter()
        .filter(|aux| {
            heif.properties(*aux)
                .iter()
                .any(|p| matches!(p, Property::Auxiliary(kind) if ALPHA.contains(&kind.as_str())))
        })
        .collect()
}

/// The `auxC` type of Apple's HDR gain map.
const APPLE_GAIN_MAP: &str = "urn:com:apple:photo:2020:aux:hdrgainmap";
/// The XMP namespace of its version, which Apple's documentation says a valid one has.
const APPLE_GAIN_MAP_NS: &str = "http://ns.apple.com/HDRGainMap/1.0/";

/// Which form a HEIC's gain map takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MapKind {
    /// An ISO 21496-1 `tmap` item, its metadata validated.
    Iso(gain_map::Metadata),
    /// Apple's auxiliary image, with the headroom the photo's maker note gives.
    Apple { headroom: f32 },
}

/// A HEIC's gain map, from its header (docs/hdr.md#heic-gain-maps).
#[derive(Clone, Debug)]
pub(super) struct Map {
    pub(super) kind: MapKind,
    /// Its size, from its header, which the decoded map must have. Windows'
    /// decoder reads no maps.
    #[cfg_attr(any(windows, target_arch = "wasm32"), allow(dead_code))]
    pub(super) size: (u32, u32),
    /// Its item: the `tmap`'s second input, or Apple's auxiliary image. libheif
    /// decodes it by this.
    #[cfg_attr(not(all(unix, not(target_vendor = "apple"))), allow(dead_code))]
    pub(super) id: u32,
    /// Coded as grey (HEVC's monochrome), as Apple's and iPhones' ISO maps are, rather
    /// than as color.
    #[cfg_attr(not(all(unix, not(target_vendor = "apple"))), allow(dead_code))]
    pub(super) grey: bool,
    /// The decoded map, where the system decoder leaves it while it decodes the
    /// image, from the same bytes.
    pub(super) decoded: Arc<OnceLock<std::result::Result<gain_map::Samples, Unsupported>>>,
}

/// The gain map of a HEIC whose primary image is laid out as `layout` and cropped
/// to `crop`: its `tmap` item, else Apple's auxiliary image with the version XMP and
/// the maker-note headroom its documentation asks for, read from this file's own
/// items. `None` for none, or for an Apple map without them, or with no headroom,
/// which isn't applied: the photo opens as its SDR base, before any refusal of the
/// map. Refused:
/// - "damaged gain-map": a `tmap` not over the primary image and one other, a map
///   that isn't an HEVC picture or grid, or larger than the image, or not its shape;
/// - "version N gain-map", "HDR-base gain-map" and the other refusals of an ISO
///   21496-1 metadata ([`gain_map::Metadata::parse`]), after the `tmap`'s own
///   version byte (0);
/// - "alternate-color gain-map": a `tmap` in the alternate's color space, which its
///   own `colr` describes;
/// - "cropped HEIC gain-map": a primary image its `clap` crops, which the map, of the
///   whole picture, isn't checked against.
fn gain_map_of(
    heif: &Heif,
    file: &mut std::fs::File,
    layout: &Layout,
    crop: Crop,
) -> std::result::Result<Option<(Map, Layout)>, Unsupported> {
    let damaged = gain_map::damaged;
    let tmap = heif.items.iter().find(|item| {
        &item.kind == b"tmap" && heif.referenced(*b"dimg", item.id).first() == Some(&heif.primary)
    });
    let (kind, id) = match tmap {
        Some(tmap) => {
            let refs = heif.referenced(*b"dimg", tmap.id);
            let [_, map] = refs.as_slice() else {
                return Err(damaged());
            };
            let data = heif.data_up_to(file, tmap.id, 4096).ok_or_else(damaged)?;
            let (version, metadata) = data.split_first().ok_or_else(damaged)?;
            if *version != 0 {
                return Err(Unsupported(format!("version {version} gain-map")));
            }
            let metadata = gain_map::Metadata::parse(metadata)?;
            let colour = heif
                .properties(tmap.id)
                .iter()
                .any(|p| matches!(p, Property::Colour(_)));
            if !metadata.base_colour_space() && colour {
                return Err(Unsupported("alternate-color gain-map".into()));
            }
            (MapKind::Iso(metadata), *map)
        }
        None => {
            let Some(aux) = heif
                .describing(*b"auxl", heif.primary)
                .into_iter()
                .find(|aux| {
                    heif.properties(*aux)
                        .iter()
                        .any(|p| matches!(p, Property::Auxiliary(kind) if kind == APPLE_GAIN_MAP))
                })
            else {
                return Ok(None);
            };
            if !apple_version(heif, file, aux) {
                return Ok(None);
            }
            let exif = heif
                .describing(*b"cdsc", heif.primary)
                .into_iter()
                .find(|id| heif.item(*id).is_some_and(|i| &i.kind == b"Exif"))
                .and_then(|id| heif.data_up_to(file, id, 16 << 20));
            let Some(headroom) = exif
                .and_then(rawmakase_interop::exif::apple_hdr)
                .and_then(gain_map::apple_headroom)
            else {
                return Ok(None);
            };
            (MapKind::Apple { headroom }, aux)
        }
    };
    let map = layout_of(heif, file, id).map_err(|_| damaged())?;
    if (crop.width, crop.height) != (layout.width, layout.height) {
        return Err(Unsupported("cropped HEIC gain-map".into()));
    }
    if !gain_map::covers((layout.width, layout.height), (map.width, map.height)) {
        return Err(damaged());
    }
    Ok(Some((
        Map {
            kind,
            size: (map.width, map.height),
            id,
            grey: map.tiles[0].1.chroma == 0,
            decoded: Default::default(),
        },
        map,
    )))
}

/// Whether Apple's gain map `aux` has an XMP item describing it that holds
/// `HDRGainMap:HDRGainMapVersion`.
fn apple_version(heif: &Heif, file: &mut std::fs::File, aux: u32) -> bool {
    heif.describing(*b"cdsc", aux).into_iter().any(|id| {
        heif.item(id)
            .is_some_and(|i| &i.kind == b"mime" && i.content_type == "application/rdf+xml")
            && heif.data_up_to(file, id, 1 << 20).is_some_and(|xmp| {
                std::str::from_utf8(&xmp)
                    .ok()
                    .and_then(|t| roxmltree::Document::parse(t.trim_end_matches('\0')).ok())
                    .is_some_and(|doc| {
                        doc.descendants().any(|n| {
                            (n.tag_name().namespace() == Some(APPLE_GAIN_MAP_NS)
                                && n.tag_name().name() == "HDRGainMapVersion")
                                || n.attributes().any(|a| {
                                    a.namespace() == Some(APPLE_GAIN_MAP_NS)
                                        && a.name() == "HDRGainMapVersion"
                                })
                        })
                    })
            })
    })
}

/// Where the image is in the decoded picture: its clean aperture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Crop {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

/// The pictures an image is decoded from: one, or a grid's tiles.
struct Layout {
    /// The whole picture's size, before its crop.
    width: u32,
    height: u32,
    /// The pictures, row by row: each item and its HEVC configuration, one
    /// for each item a grid lists however often.
    tiles: Vec<(u32, Arc<hevc::Config>)>,
    /// Each picture's size.
    tile: (u32, u32),
}

pub(super) struct HeicFile {
    crop: Crop,
    /// More than 8 bits per sample, from `hvcC`.
    deep: bool,
    /// The file and its boxes, to read the pictures from when decoding. The
    /// system decoder reads this open file too, never the path again, so
    /// what it decodes is what the header's checks passed.
    file: std::fs::File,
    heif: Heif,
    layout: Layout,
    /// Every picture the system decoder decodes, each item as often as it
    /// is placed: the image's tiles, then its alpha's.
    pictures: Vec<(u32, Arc<hevc::Config>)>,
    icc: Option<Vec<u8>>,
    nclx: Option<Nclx>,
    /// The HEVC SPS VUI color description shared by all tiles of the primary image.
    vui: Option<hevc::Vui>,
    orientation: Orientation,
    refused: Option<Unsupported>,
    /// Its gain map, read where the system decoder decodes maps (not on Windows),
    /// or why it is refused.
    map: std::result::Result<Option<Map>, Unsupported>,
    /// The map's pictures, which the system decoder decodes with the image's when
    /// asked for the map.
    map_pictures: Vec<(u32, Arc<hevc::Config>)>,
    /// The size it decodes at, smaller than its own, and its pixels decoded
    /// at that size, when [`HeicFile::reaching`] decoded it so.
    reduced: Option<(u32, u32)>,
    small: Option<Vec<u8>>,
    /// The file's own thumbnail of the image (a `thmb` item), when it reaches
    /// that size and is the image in small ([`HeicFile::reaching`]).
    own_thumbnail: Option<(u32, Arc<hevc::Config>)>,
}

impl HeicFile {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let mut file = std::fs::File::open(path)?;
        let heif = Heif::read(&mut file).ok_or_else(|| anyhow!("Could not read the HEIF file"))?;
        let primary = heif
            .item(heif.primary)
            .ok_or_else(|| anyhow!("The HEIF file has no image"))?;
        if let Some(kind) = heif.unread_essential(heif.primary) {
            let kind = String::from_utf8_lossy(&kind);
            let why = format!("The HEIF image needs `{kind}`, which RAWmakase can't read");
            return Err(Refused(why).into());
        }
        if !matches!(&primary.kind, b"hvc1" | b"grid") {
            return Err(Refused("The HEIF image is not HEVC".into()).into());
        }
        let layout = layout_of(&heif, &mut file, heif.primary)?;
        let alphas = alpha(&heif, heif.primary)
            .into_iter()
            .map(|id| layout_of(&heif, &mut file, id))
            .collect::<Result<Vec<_>>>()?;
        // Every tile is decoded whole, the alpha's too, so the tiles, which
        // cover the image, bound the work.
        ensure!(
            within_limit(std::iter::once(&layout).chain(&alphas)),
            "Image too large to preview"
        );
        let pictures = std::iter::once(&layout)
            .chain(&alphas)
            .flat_map(|l| l.tiles.iter().cloned())
            .collect();
        let props = heif.properties(heif.primary);
        let crop = crop(&props, layout.width, layout.height)?;
        // The map's pictures are held to the limits too, as the decoder decodes them
        // with the image; a map beyond them is damaged, and the image still opens.
        let mut map_pictures = Vec::new();
        let map = match cfg!(not(windows)) {
            true => gain_map_of(&heif, &mut file, &layout, crop).and_then(|found| match found {
                Some((map, pictures))
                    if within_limit([&layout, &pictures].into_iter().chain(&alphas)) =>
                {
                    map_pictures = pictures.tiles;
                    Ok(Some(map))
                }
                Some(_) => Err(gain_map::damaged()),
                None => Ok(None),
            }),
            false => Ok(None),
        };
        let (icc, nclx) = heif::colour(&props);
        let (tile_icc, tile_nclx) = heif::colour(&heif.properties(layout.tiles[0].0));
        let (icc, nclx) = (icc.or(tile_icc), nclx.or(tile_nclx));
        let (depth, chroma) = (layout.tiles[0].1.depth, layout.tiles[0].1.chroma);
        ensure!(
            layout
                .tiles
                .iter()
                .all(|(_, c)| (c.depth, c.chroma) == (depth, chroma)),
            "The HEIF image's tiles differ in depth or chroma"
        );
        let vui = layout.tiles[0]
            .1
            .vui
            .filter(|first| layout.tiles.iter().all(|(_, c)| c.vui == Some(*first)));
        let animated = [b"msf1", b"hevc", b"hevx", b"hevm", b"hevs"];
        // The system's decoder decides what chroma and depth it reads, and
        // says what to install when there is none.
        let refused = if let Some(why) = heif::hdr_refusal(nclx, icc.as_deref(), vui) {
            Some(why)
        } else if heif.brands.iter().any(|b| animated.contains(&b)) {
            Some(Unsupported("animated".into()))
        } else {
            None
        };
        Ok(Self {
            crop,
            deep: depth > 8,
            file,
            orientation: heif::transforms(&props),
            heif,
            layout,
            pictures,
            icc,
            nclx,
            vui,
            refused,
            map,
            map_pictures,
            reduced: None,
            small: None,
            own_thumbnail: None,
        })
    }

    /// Decode it within `edge` pixels on its long side, as the system decoder
    /// makes a thumbnail, where that decoder makes one ImageIO's way (on Apple's
    /// systems; with libheif, below, only from the file's own) and the image is
    /// larger: an 8-bit SDR image, its whole picture
    /// shown (no clean aperture cropping it) and without alpha, as phones take
    /// them. Its size is then the thumbnail's ([`ImageDecoder::dimensions`]),
    /// and its gain map isn't decoded. An HDR image is decoded whole, as its
    /// light decodes ([`HeicFile::hdr_decodes`]) only from the picture ImageIO
    /// decodes whole; a cropped, deeper or transparent one too, which no test
    /// file shows ImageIO's thumbnail of to be the image.
    ///
    /// The file's own thumbnail is used where it reaches the size, as an
    /// iPhone 13 Pro's 320×240 does for Import Photos' 240 pixels (4 ms where
    /// ImageIO took 121 to make one from the image, on an M4 Pro): an 8-bit HEVC picture,
    /// uncropped and turned as the image is, of its shape to within a pixel,
    /// and the image's only one. With libheif (as on Linux), which makes no
    /// thumbnail of its own, only such a thumbnail is decoded small, at its own
    /// size, and only when it has the image's `colr`, as libheif doesn't
    /// convert it to the image's colors, and libheif is 1.17 or later, which
    /// opens it by its item.
    ///
    /// The thumbnail is made here, while the image can still be decoded whole
    /// instead: one the system decoder fails to make leaves it to be, as before.
    pub(super) fn reaching(&mut self, edge: u32) {
        let Some(size) = self.thumbnail_size(edge) else {
            return;
        };
        // The image's pictures, and its own thumbnail's, pass the checks a
        // whole decode makes before ImageIO may read them; failing those, the
        // whole decode fails as it did.
        if self.stored().is_err() || self.coded_within().is_err() {
            return;
        }
        if let Some(own) = self.own_thumbnail.clone() {
            let own = [own];
            if self.stored_in(&own).is_err() || self.coded_in(&own, None).is_err() {
                self.own_thumbnail = None;
            }
        }
        let image = (self.layout.width, self.layout.height);
        match thumbnail(self, size) {
            Ok(Pixels { width, height, rgb }) if reaches(image, size, (width, height)) => {
                self.reduced = Some((width, height));
                self.small = Some(rgb);
                self.map = Ok(None);
                self.map_pictures.clear();
            }
            _ => self.own_thumbnail = None,
        }
    }

    /// The size [`HeicFile::reaching`] makes its thumbnail at, when it makes
    /// one, and the file's own thumbnail it may be made from.
    fn thumbnail_size(&mut self, edge: u32) -> Option<(u32, u32)> {
        let (width, height) = (self.layout.width, self.layout.height);
        let whole = Crop {
            left: 0,
            top: 0,
            width,
            height,
        };
        let alpha = self.pictures.len() != self.layout.tiles.len();
        if !cfg!(unix)
            || heif::names_hdr(self.nclx, self.icc.as_deref())
            || self.deep
            || self.crop != whole
            || alpha
            || width.max(height) <= edge
        {
            return None;
        }
        // The size the thumbnail module fits an image to, so its own shrink
        // leaves this one as it is.
        let scale = edge as f32 / width.max(height) as f32;
        let side = |s: u32| ((s as f32 * scale).round() as u32).max(1);
        let size = (side(width), side(height));
        // Only a file with one thumbnail of the image: ImageIO chooses which it
        // reads, and the one checked here, and held to the limits before it is
        // read, must be that one.
        let thumbnails = self.heif.describing(*b"thmb", self.heif.primary);
        self.own_thumbnail = <[u32; 1]>::try_from(thumbnails).ok().and_then(|[id]| {
            let (hvcc, thumbnail) = picture(&self.heif, id, false).ok()?;
            let config = config(hvcc).ok()?;
            let props = self.heif.properties(id);
            let cropped = props
                .iter()
                .any(|p| matches!(p, Property::CleanAperture(_)));
            let turned = heif::transforms(&props) == self.orientation;
            // libheif decodes it in its own colors, which must be the image's;
            // ImageIO converts it to them.
            let colored = cfg!(target_vendor = "apple")
                || heif::colour(&props) == (self.icc.clone(), self.nclx);
            let reached = reaches((width, height), size, thumbnail);
            (config.depth == 8 && !cropped && turned && colored && reached)
                .then(|| (id, Arc::new(config)))
        });
        // Elsewhere only a file's own thumbnail is decoded small, where libheif
        // can open it.
        let own = self.own_thumbnail.is_some() && own_thumbnails_decode();
        (cfg!(target_vendor = "apple") || own).then_some(size)
    }

    pub(super) fn refusal(&self) -> Option<Unsupported> {
        self.refused.as_ref().map(|r| Unsupported(r.0.clone()))
    }

    /// Whether its light decodes exactly: PQ or HLG, its `nclx`'s or its ICC
    /// profile's, that [`heif::hdr_refusal`] doesn't refuse.
    pub(super) fn hdr_decodes(&self) -> bool {
        let icc = self.icc.as_deref();
        heif::names_hdr(self.nclx, icc) && heif::hdr_refusal(self.nclx, icc, self.vui).is_none()
    }

    /// Its gain map, as [`gain_map_of`] reads it; refused or not, the image opens
    /// in the Library.
    pub(super) fn gain_map(&self) -> std::result::Result<Option<Map>, Unsupported> {
        match &self.map {
            Ok(map) => Ok(map.clone()),
            Err(why) => Err(Unsupported(why.0.clone())),
        }
    }

    /// Whether every picture's data is in the file, before any decoder reads
    /// it: the header, not the decoder, says a file cut short is one, whose
    /// pixels a system decoder might make up for.
    fn stored(&mut self) -> Result<()> {
        let pictures = self.pictures.clone();
        self.stored_in(&pictures)
    }

    /// [`HeicFile::stored`] of `pictures`.
    fn stored_in(&mut self, pictures: &[(u32, Arc<hevc::Config>)]) -> Result<()> {
        let mut checked = std::collections::HashSet::new();
        for (id, _) in pictures {
            ensure!(
                !checked.insert(*id) || self.heif.stored_within(&mut self.file, *id),
                "The HEIF image data is missing or cut off"
            );
        }
        Ok(())
    }

    /// Whether the pictures, at the size their SPS code them, take no more
    /// than [`MAX_PIXELS`] together. The system's decoder decodes a picture
    /// at its coded size, padding and all, whatever the header says, so this,
    /// not the header, bounds its work. A coded size larger than the header's
    /// is not refused itself: encoders pad (Apple's codes a 64×64 picture as
    /// 160×64), and the decoded image is still held to the header's size.
    fn coded_within(&mut self) -> Result<()> {
        let pictures = self.pictures.clone();
        let expected_vui = if self.nclx.is_none() && self.hdr_decodes() {
            self.vui
        } else {
            None
        };
        self.coded_in(&pictures, expected_vui)
    }

    /// [`HeicFile::coded_within`] of `pictures`. When `expected_vui` is `Some`,
    /// primary image tiles' in-band SPS NAL units (if any) must agree with it.
    fn coded_in(
        &mut self,
        pictures: &[(u32, Arc<hevc::Config>)],
        expected_vui: Option<hevc::Vui>,
    ) -> Result<()> {
        let too_large = || anyhow!("The HEVC image is coded at more than 150 megapixels");
        // Each distinct picture, and how often it is placed.
        let mut placed: Vec<(u32, u128, &hevc::Config)> = Vec::new();
        for (id, config) in pictures {
            match placed.iter_mut().find(|(placed, ..)| placed == id) {
                Some((_, count, _)) => *count += 1,
                None => placed.push((*id, 1, config)),
            }
        }
        // The sizes the configurations code first, which read no data.
        let configured = |c: &hevc::Config| c.coded.iter().map(|s| hevc::area(*s)).max();
        ensure!(
            coded_fits(
                placed
                    .iter()
                    .map(|(_, n, c)| n * configured(c).unwrap_or(0))
            ),
            too_large()
        );
        // Then each picture's own SPS, read from its data. Pictures stored
        // apart lie apart in the file, so their data together is no larger
        // than it; more is extents repeating one stretch of it, refused
        // before it is read. Pictures with the same stored data, as a grid's
        // identical tiles may have, read and count it once.
        let larger = || anyhow!("The HEIF image data is larger than the file");
        let mut budget = self.file.metadata()?.len();
        let mut counted = std::collections::HashSet::new();
        let mut read = HashMap::new();
        let mut total = 0;
        for (id, count, config) in placed {
            let stored = self
                .heif
                .extents(id)
                .ok_or_else(|| anyhow!("The HEIF image data is missing or cut off"))?;
            let check_vui =
                expected_vui.filter(|_| self.layout.tiles.iter().any(|(tid, _)| *tid == id));
            let extent_key = (stored.clone(), config.length_size);
            let key = (stored, config.length_size, check_vui);
            let in_data = match read.get(&key) {
                Some(largest) => *largest,
                None => {
                    let len = key.0.1.iter().try_fold(0u64, |n, (_, l)| n.checked_add(*l));
                    if counted.insert(extent_key) {
                        budget = len
                            .and_then(|len| budget.checked_sub(len))
                            .ok_or_else(larger)?;
                    }
                    let data = self
                        .heif
                        .data_up_to(&mut self.file, id, len.unwrap_or(0))
                        .ok_or_else(|| anyhow!("The HEIF image data is missing or cut off"))?;
                    let largest = hevc::largest_coded_in(&data, config.length_size, check_vui)
                        .ok_or_else(|| anyhow!("The HEVC image data is corrupt"))?;
                    *read.entry(key).or_insert(largest)
                }
            };
            total += count * in_data.max(configured(config).unwrap_or(0));
            ensure!(coded_fits(std::iter::once(total)), too_large());
        }
        Ok(())
    }

    /// The whole file, from the open file the header was read from, for a
    /// system decoder that reads it from memory.
    #[cfg(unix)]
    fn bytes(&mut self) -> Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut bytes = Vec::new();
        self.file.seek(SeekFrom::Start(0))?;
        self.file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Whether a picture of `width` × `height` is this image: the whole
    /// picture, or its crop alone. A system decoder's size is checked so
    /// before anything that size is allocated.
    #[cfg_attr(not(any(unix, windows)), allow(dead_code))]
    fn expects(&self, width: u32, height: u32) -> bool {
        (width, height) == (self.layout.width, self.layout.height)
            || (width, height) == (self.crop.width, self.crop.height)
    }
}

/// Whether a `w` × `h` thumbnail of a `width` × `height` image is at least
/// `size` on its long side and of the image's shape to within a pixel.
fn reaches((width, height): (u32, u32), size: (u32, u32), (w, h): (u32, u32)) -> bool {
    let shape = (u64::from(w) * u64::from(height)).abs_diff(u64::from(h) * u64::from(width));
    w.max(h) >= size.0.max(size.1) && shape <= u64::from(width.max(height))
}

/// An `hvc1` item's HEVC configuration (`hvcC`) and size; the item may be a
/// grid's `tile`, which may not be cropped or turned itself.
fn picture(heif: &Heif, id: u32, tile: bool) -> Result<(&[u8], (u32, u32))> {
    let item = heif
        .item(id)
        .ok_or_else(|| anyhow!("The HEIF image is missing a tile"))?;
    if &item.kind != b"hvc1" {
        return Err(Refused("The HEIF image is not HEVC".into()).into());
    }
    if let Some(kind) = heif.unread_essential(id) {
        let kind = String::from_utf8_lossy(&kind);
        let why = format!("The HEIF image needs `{kind}`, which RAWmakase can't read");
        return Err(Refused(why).into());
    }
    let props = heif.properties(id);
    let transformed = props.iter().any(|p| {
        matches!(
            p,
            Property::CleanAperture(_) | Property::Rotation(_) | Property::Mirror(_)
        )
    });
    if tile && transformed {
        let why = "The HEIF image's tiles are cropped or turned, which RAWmakase can't read";
        return Err(Refused(why.into()).into());
    }
    let size = props
        .iter()
        .find_map(|p| match p {
            Property::Size(w, h) => Some((*w, *h)),
            _ => None,
        })
        .filter(|(w, h)| *w > 0 && *h > 0)
        .ok_or_else(|| anyhow!("The HEIF image has no size"))?;
    let hvcc = props
        .iter()
        .find_map(|p| match p {
            Property::HevcConfig(c) => Some(c.as_slice()),
            _ => None,
        })
        .ok_or_else(|| anyhow!("The HEIF image has no HEVC configuration"))?;
    Ok((hvcc, size))
}

fn config(hvcc: &[u8]) -> Result<hevc::Config> {
    hevc::Config::read(hvcc)
        .ok_or_else(|| anyhow!("The HEIF image's HEVC configuration can't be read"))
}

/// The pictures item `id` is decoded from: itself, an `hvc1`, or a grid's
/// tiles.
fn layout_of(heif: &Heif, file: &mut std::fs::File, id: u32) -> Result<Layout> {
    match heif.item(id).map(|i| &i.kind) {
        Some(b"grid") => grid(heif, file, id),
        _ => {
            let (hvcc, (width, height)) = picture(heif, id, false)?;
            Ok(Layout {
                width,
                height,
                tiles: vec![(id, Arc::new(config(hvcc)?))],
                tile: (width, height),
            })
        }
    }
}

/// A `grid` item (ISO/IEC 23008-12 6.6.2.3): its size, and its tiles, all of
/// one size, which cover it without a row or column left over.
fn grid(heif: &Heif, file: &mut std::fs::File, id: u32) -> Result<Layout> {
    let bad = || anyhow!("The HEIF image's grid can't be read");
    let data = heif.data_up_to(file, id, 64).ok_or_else(bad)?;
    let (rows, columns) = match data.get(..4) {
        Some([0, _, rows, columns]) => (u32::from(*rows) + 1, u32::from(*columns) + 1),
        _ => return Err(bad()),
    };
    let (width, height) = if data[1] & 1 == 0 {
        let size = data.get(4..8).ok_or_else(bad)?;
        (
            u32::from(u16::from_be_bytes([size[0], size[1]])),
            u32::from(u16::from_be_bytes([size[2], size[3]])),
        )
    } else {
        let size = data.get(4..12).ok_or_else(bad)?;
        (
            u32::from_be_bytes(size[..4].try_into()?),
            u32::from_be_bytes(size[4..].try_into()?),
        )
    };
    let ids = heif.referenced(*b"dimg", id);
    ensure!(
        ids.len() as u32 == rows * columns,
        "The HEIF image's grid has {} tiles, not {}",
        ids.len(),
        rows * columns
    );
    // A grid may list a tile more than once, and its tiles share one
    // configuration as a rule: each tile and each configuration is read once.
    let (mut read, mut configs) = (HashMap::new(), HashMap::new());
    for id in &ids {
        if !read.contains_key(id) {
            let (hvcc, size) = picture(heif, *id, true)?;
            let parsed = match configs.get(hvcc) {
                Some(parsed) => Arc::clone(parsed),
                None => Arc::clone(configs.entry(hvcc).or_insert(Arc::new(config(hvcc)?))),
            };
            read.insert(*id, (parsed, size));
        }
    }
    let tile = read[&ids[0]].1;
    ensure!(
        read.values().all(|(_, size)| *size == tile),
        "The HEIF image's tiles differ in size"
    );
    let covers = |count: u32, size: u32, full: u32| {
        full > 0
            && u64::from(count) * u64::from(size) >= u64::from(full)
            && u64::from(count - 1) * u64::from(size) < u64::from(full)
    };
    ensure!(
        covers(columns, tile.0, width) && covers(rows, tile.1, height),
        "The HEIF image's tiles don't cover it"
    );
    Ok(Layout {
        width,
        height,
        tiles: ids
            .iter()
            .map(|id| (*id, Arc::clone(&read[id].0)))
            .collect(),
        tile,
    })
}

/// The part of a `width` × `height` picture a `clap` keeps: its size rounded,
/// its left and top edges rounded down, as libheif crops; the whole picture
/// without one.
fn crop(props: &[&Property], width: u32, height: u32) -> Result<Crop> {
    let Some(clap) = props.iter().find_map(|p| match p {
        Property::CleanAperture(c) => Some(*c),
        _ => None,
    }) else {
        return Ok(Crop {
            left: 0,
            top: 0,
            width,
            height,
        });
    };
    let round = |(n, d): (u32, u32)| (i128::from(n) + i128::from(d) / 2) / i128::from(d);
    // The centre's offset, plus half of what the crop leaves out:
    // offset + (full - size) / 2, over the denominator 2 × od × sd.
    let edge = |(on, od): (i32, u32), full: u32, (sn, sd): (u32, u32)| {
        let (on, od, full) = (i128::from(on), i128::from(od), i128::from(full));
        let (sn, sd) = (i128::from(sn), i128::from(sd));
        (2 * on * sd + full * od * sd - sn * od).div_euclid(2 * od * sd)
    };
    let (w, h) = (round(clap.width), round(clap.height));
    let left = edge(clap.horizontal_offset, width, clap.width);
    let top = edge(clap.vertical_offset, height, clap.height);
    ensure!(
        w > 0
            && h > 0
            && left >= 0
            && top >= 0
            && left + w <= width.into()
            && top + h <= height.into(),
        "The HEIF image's crop is outside it"
    );
    // Each is within `width` or `height`, so fits.
    Ok(Crop {
        left: left as u32,
        top: top as u32,
        width: w as u32,
        height: h as u32,
    })
}

impl ImageDecoder for HeicFile {
    fn dimensions(&self) -> (u32, u32) {
        self.reduced.unwrap_or((self.crop.width, self.crop.height))
    }
    fn color_type(&self) -> image::ColorType {
        if self.deep {
            image::ColorType::Rgb16
        } else {
            image::ColorType::Rgb8
        }
    }
    fn icc_profile(&mut self) -> image::ImageResult<Option<Vec<u8>>> {
        Ok(heif::profile(self.icc.as_ref(), self.nclx))
    }
    fn orientation(&mut self) -> image::ImageResult<Orientation> {
        Ok(self.orientation)
    }
    fn read_image(mut self, buf: &mut [u8]) -> image::ImageResult<()> {
        let failed = |e: anyhow::Error| {
            image::ImageError::Decoding(image::error::DecodingError::new(
                image::error::ImageFormatHint::Name("HEIF".into()),
                e.to_string(),
            ))
        };
        // A thumbnail made small by [`HeicFile::reaching`], its checks passed.
        if let Some(rgb) = self.small.take() {
            if rgb.len() != buf.len() {
                return Err(failed(anyhow!(
                    "The HEIF thumbnail is not the size asked for"
                )));
            }
            buf.copy_from_slice(&rgb);
            return Ok(());
        }
        let (crop, deep) = (self.crop, self.deep);
        let full = (self.layout.width, self.layout.height);
        self.stored().map_err(failed)?;
        self.coded_within().map_err(failed)?;
        // The map's pictures pass the same checks, with the image's, before the decoder
        // is asked for them; a map that doesn't is damaged, and the image still
        // decodes without it.
        if let Ok(Some(map)) = &self.map {
            let (map, ours) = (map.clone(), self.map_pictures.clone());
            let all: Vec<_> = self.pictures.iter().chain(&ours).cloned().collect();
            if self.stored_in(&ours).is_err() || self.coded_in(&all, None).is_err() {
                let _ = map.decoded.set(Err(gain_map::damaged()));
                self.map = Ok(None);
            }
        }
        let Pixels { width, height, rgb } = pixels(self).map_err(failed)?;
        // The whole picture, cropped here, or the crop alone: any other size
        // is not the image the header describes (a system decoder that turned
        // it, say), and is not shown.
        let (left, top) = if (width, height) == full {
            (crop.left, crop.top)
        } else if (width, height) == (crop.width, crop.height) {
            (0, 0)
        } else {
            return Err(failed(anyhow!("The HEIF image is not the size it says")));
        };
        // Bytes per pixel: three samples of one or two bytes.
        let pixel = if deep { 6 } else { 3 };
        let (row, kept) = (width as usize * pixel, crop.width as usize * pixel);
        if kept * crop.height as usize != buf.len() || rgb.len() != row * height as usize {
            return Err(failed(anyhow!("The HEIF image is not the size it says")));
        }
        for (y, out) in buf.chunks_exact_mut(kept).enumerate() {
            let start = (top as usize + y) * row + left as usize * pixel;
            out.copy_from_slice(&rgb[start..start + kept]);
        }
        Ok(())
    }
    fn read_image_boxed(self: Box<Self>, buf: &mut [u8]) -> image::ImageResult<()> {
        (*self).read_image(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_interop::isobmff::CleanAperture;

    fn clap(width: (u32, u32), height: (u32, u32), h: (i32, u32), v: (i32, u32)) -> Property {
        Property::CleanAperture(CleanAperture {
            width,
            height,
            horizontal_offset: h,
            vertical_offset: v,
        })
    }

    #[test]
    fn a_clean_aperture_crops_around_its_centre() {
        let crop_of = |p: Property, w, h| crop(&[&p], w, h);
        // libheif's 16x12 coded as 64x64: centred, offset half the difference.
        assert_eq!(
            crop_of(clap((16, 1), (12, 1), (-24, 1), (-26, 1)), 64, 64).unwrap(),
            Crop {
                left: 0,
                top: 0,
                width: 16,
                height: 12
            }
        );
        // avifenc's --crop 2,2,8,8 of 16x12: a centre 2 left of the picture's.
        assert_eq!(
            crop_of(clap((8, 1), (8, 1), (-4, 2), (0, 1)), 16, 12).unwrap(),
            Crop {
                left: 2,
                top: 2,
                width: 8,
                height: 8
            }
        );
        // An odd difference: the left edge rounds down.
        assert_eq!(
            crop_of(clap((3, 1), (4, 1), (0, 1), (0, 1)), 4, 4)
                .unwrap()
                .left,
            0
        );
        // Without a clap, the whole picture.
        assert_eq!(
            crop(&[], 5, 7).unwrap(),
            Crop {
                left: 0,
                top: 0,
                width: 5,
                height: 7
            }
        );
    }

    /// An Apple map that isn't applied (no maker-note headroom, or no version
    /// XMP) is no map: nothing about it, a crop among them, refuses the photo.
    #[test]
    fn an_apple_map_without_its_headroom_refuses_nothing() {
        let fixture = |name: &str| {
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats")
                .join(name)
        };
        // A crop smaller than the image, which refuses an applied map.
        let cropped = |layout: &Layout| Crop {
            left: 0,
            top: 0,
            width: layout.width - 2,
            height: layout.height,
        };
        for (name, applied) in [
            ("apple-gain-map.heic", true),
            ("apple-gain-map-no-headroom.heic", false),
            ("apple-gain-map-unversioned.heic", false),
        ] {
            let mut file = std::fs::File::open(fixture(name)).unwrap();
            let heif = Heif::read(&mut file).unwrap();
            let layout = layout_of(&heif, &mut file, heif.primary).unwrap();
            let found = gain_map_of(&heif, &mut file, &layout, cropped(&layout));
            match applied {
                true => assert_eq!(
                    found.err().map(|e| e.0).as_deref(),
                    Some("cropped HEIC gain-map")
                ),
                false => assert!(found.unwrap().is_none(), "{name}"),
            }
        }
    }

    /// The tiles, decoded whole, are held to 150 MP, without overflowing
    /// however large a tile says it is.
    #[test]
    fn tiles_are_held_to_150_megapixels() {
        let tiles = |count: usize, tile: (u32, u32)| Layout {
            width: 0,
            height: 0,
            tiles: vec![(1, Arc::new(config_of(&[]))); count],
            tile,
        };
        let fits = |layouts: &[Layout]| within_limit(layouts);
        assert!(fits(&[tiles(192, (512, 512))]));
        assert!(fits(&[tiles(1, (12_247, 12_247))]));
        assert!(!fits(&[tiles(2, (8_661, 8_661))]));
        assert!(!fits(&[tiles(4, (1 << 31, 1 << 31))]));
        assert!(!fits(&[tiles(65_536, (u32::MAX, u32::MAX))]));
        // An alpha counts with its image.
        assert!(fits(&[tiles(1, (8_661, 8_661))]));
        assert!(!fits(&[tiles(1, (8_661, 8_661)), tiles(1, (8_661, 8_661))]));
    }

    fn config_of(coded: &[(u32, u32)]) -> hevc::Config {
        hevc::Config {
            depth: 8,
            chroma: 1,
            length_size: 4,
            coded: coded.to_vec(),
            vui: None,
        }
    }

    #[test]
    fn pictures_are_held_to_150_megapixels_as_coded() {
        let fits = |sizes: &[(u32, u32)]| coded_fits(sizes.iter().map(|s| hevc::area(*s)));
        // Apple's encoder codes a 64×64 picture as 160×64.
        assert!(fits(&[(160, 64)]));
        assert!(fits(&[(12_247, 12_247)]));
        assert!(!fits(&[(12_248, 12_248)]));
        // A tile counts as often as it is placed.
        assert!(fits(&[(8_661, 8_661)]));
        assert!(!fits(&[(8_661, 8_661); 2]));
        assert!(!fits(&[(u32::MAX, u32::MAX); 4096]));
        // No SPS: nothing the system's decoder can decode.
        assert!(fits(&[(0, 0)]));
    }

    /// A box of `kind` around `body`.
    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = (8 + body.len() as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(body);
        out
    }

    /// A full box: version 0 and no flags before `body`.
    fn full(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        bx(kind, &[&[0, 0, 0, 0], body].concat())
    }

    /// An `hvc1` item of a HEIC: its id, size, `auxC` type when it is an
    /// auxiliary image, and its data as extents of the `mdat`'s bytes
    /// (offset, length).
    #[derive(Clone)]
    struct Picture {
        id: u16,
        size: (u32, u32),
        auxiliary: Option<&'static str>,
        extents: Vec<(u32, u32)>,
    }

    /// A HEIC of `pictures`, the first the primary image and each other one
    /// its alpha (an `auxl` reference to it), or its thumbnail (a `thmb` one)
    /// given [`THUMBNAIL`] as its auxiliary type, all with `hvcc`, and `mdat`.
    fn heic(pictures: &[Picture], hvcc: &[u8], mdat: &[u8]) -> Vec<u8> {
        let ftyp = bx(b"ftyp", b"heic\0\0\0\0mif1heic");
        let pitm = full(b"pitm", &pictures[0].id.to_be_bytes());
        let mut iinf = (pictures.len() as u16).to_be_bytes().to_vec();
        for p in pictures {
            let infe = [
                &[2, 0, 0, 0][..],
                &p.id.to_be_bytes(),
                &[0, 0],
                b"hvc1",
                &[0],
            ]
            .concat();
            iinf.extend(bx(b"infe", &infe));
        }
        // Properties: hvcC, then each picture's ispe, then each auxC.
        let mut ipco = bx(b"hvcC", hvcc);
        let mut ipma = (pictures.len() as u32).to_be_bytes().to_vec();
        for (i, p) in pictures.iter().enumerate() {
            let size = [p.size.0.to_be_bytes(), p.size.1.to_be_bytes()].concat();
            ipco.extend(full(b"ispe", &size));
            let mut associated = vec![0x81, 2 + i as u8];
            if let Some(kind) = p.auxiliary.filter(|kind| *kind != THUMBNAIL) {
                ipco.extend(full(b"auxC", &[kind.as_bytes(), &[0]].concat()));
                associated.push(1 + pictures.len() as u8 + i as u8);
            }
            ipma.extend(p.id.to_be_bytes());
            ipma.push(associated.len() as u8);
            ipma.extend(associated);
        }
        let iprp = bx(
            b"iprp",
            &[bx(b"ipco", &ipco), full(b"ipma", &ipma)].concat(),
        );
        let mut iref = Vec::new();
        for p in &pictures[1..] {
            let to = [p.id.to_be_bytes(), [0, 1], pictures[0].id.to_be_bytes()].concat();
            let kind = match p.auxiliary {
                Some(THUMBNAIL) => b"thmb",
                _ => b"auxl",
            };
            iref.extend(bx(kind, &to));
        }
        let iref = full(b"iref", &iref);
        // iloc version 1, 4-byte offsets and lengths, offsets from the
        // file's start: the mdat comes after the meta box, whose size the
        // offsets don't change.
        let iloc = |at: u32| {
            let mut body = vec![1, 0, 0, 0, 0x44, 0x00];
            body.extend((pictures.len() as u16).to_be_bytes());
            for p in pictures {
                body.extend(p.id.to_be_bytes());
                body.extend([0, 0, 0, 0]);
                body.extend((p.extents.len() as u16).to_be_bytes());
                for (offset, length) in &p.extents {
                    body.extend((at + offset).to_be_bytes());
                    body.extend(length.to_be_bytes());
                }
            }
            bx(b"iloc", &body)
        };
        let meta = |at| {
            let boxes = [
                pitm.clone(),
                full(b"iinf", &iinf),
                iprp.clone(),
                iref.clone(),
                iloc(at),
            ];
            full(b"meta", &boxes.concat())
        };
        let at = (ftyp.len() + meta(0).len() + 8) as u32;
        [ftyp, meta(at), bx(b"mdat", mdat)].concat()
    }

    /// metadata.heic's HEVC configuration and its picture's data.
    fn coded() -> (Vec<u8>, Vec<u8>) {
        let path =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats/metadata.heic");
        let mut file = std::fs::File::open(path).unwrap();
        let heif = Heif::read(&mut file).unwrap();
        let hvcc = heif
            .properties(heif.primary)
            .into_iter()
            .find_map(|p| match p {
                Property::HevcConfig(c) => Some(c.clone()),
                _ => None,
            })
            .unwrap();
        (hvcc, heif.data(&mut file, heif.primary).unwrap())
    }

    const ALPHA: &str = "urn:mpeg:mpegB:cicp:systems:auxiliary:alpha";
    /// Not an `auxC` type: [`heic`]'s mark of a thumbnail.
    const THUMBNAIL: &str = "thmb";

    /// A thumbnail decoded small uses the file's own thumbnail only when it
    /// reaches the size and is the image's only one: ImageIO chooses which it
    /// reads, so a second, unchecked one (larger than the limits, say) is never
    /// let through. With libheif, nothing else is decoded small.
    #[test]
    #[cfg(unix)]
    fn only_an_image_s_one_thumbnail_reaching_the_size_is_its_own() {
        let (hvcc, data) = coded();
        let extents = vec![(0, data.len() as u32)];
        let picture = |id, size, auxiliary| Picture {
            id,
            size,
            auxiliary,
            extents: extents.clone(),
        };
        let image = picture(1, (64, 48), None);
        let cases = [
            (vec![image.clone()], 32, false),
            (
                vec![image.clone(), picture(2, (32, 24), Some(THUMBNAIL))],
                32,
                true,
            ),
            (
                vec![image.clone(), picture(2, (32, 24), Some(THUMBNAIL))],
                40,
                false,
            ),
            (
                vec![image.clone(), picture(2, (24, 32), Some(THUMBNAIL))],
                32,
                false,
            ),
            (
                vec![
                    image,
                    picture(2, (32, 24), Some(THUMBNAIL)),
                    picture(3, (16, 12), Some(THUMBNAIL)),
                ],
                16,
                false,
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        for (i, (pictures, edge, own)) in cases.into_iter().enumerate() {
            let path = dir.path().join(format!("{i}.heic"));
            std::fs::write(&path, heic(&pictures, &hvcc, &data)).unwrap();
            let mut file = HeicFile::open(&path).unwrap();
            let small = file.thumbnail_size(edge).is_some();
            let decodes = own && own_thumbnails_decode();
            assert_eq!(small, decodes || cfg!(target_vendor = "apple"), "{i}");
            assert_eq!(file.own_thumbnail.is_some(), own, "{i}");
        }
    }

    /// libheif decodes a thumbnail in its own colors, so one whose `colr` isn't
    /// the image's is not used, and the image is decoded whole.
    #[test]
    #[cfg(all(unix, not(target_vendor = "apple")))]
    fn with_libheif_a_thumbnail_in_other_colors_is_not_its_own() {
        let path = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../../tests/data/formats/thumbnailed.heic");
        if !own_thumbnails_decode() {
            return;
        }
        let mut file = HeicFile::open(&path).unwrap();
        assert_eq!(file.thumbnail_size(240), Some((240, 180)));
        assert!(file.own_thumbnail.is_some());
        let mut other = HeicFile::open(&path).unwrap();
        other.icc = None;
        assert_eq!(other.thumbnail_size(240), None);
        assert!(other.own_thumbnail.is_none());
    }

    /// A system decoder decodes an image's alpha with it, so the alpha is
    /// held to the 150 MP its image is, together with it: an alpha of 150 MP
    /// alone would fit, but not with its 64×64 image.
    #[test]
    fn an_alpha_image_counts_towards_150_megapixels() {
        let (hvcc, data) = coded();
        let extents = vec![(0, data.len() as u32)];
        let file = heic(
            &[
                Picture {
                    id: 1,
                    size: (64, 64),
                    auxiliary: None,
                    extents: extents.clone(),
                },
                Picture {
                    id: 2,
                    size: (10_000, 15_000),
                    auxiliary: Some(ALPHA),
                    extents,
                },
            ],
            &hvcc,
            &data,
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge-alpha.heic");
        std::fs::write(&path, file).unwrap();
        let error = HeicFile::open(&path).err().map(|e| e.to_string());
        assert_eq!(error.as_deref(), Some("Image too large to preview"));
    }

    /// libheif writes its alpha as an `auxl` image of MPEG's alpha type.
    #[test]
    fn a_heics_alpha_is_among_the_pictures_decoded() {
        let path =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/data/formats/half-alpha.heic");
        assert_eq!(HeicFile::open(&path).unwrap().pictures.len(), 2);
    }

    /// An alpha whose data is cut off is refused before any decoder reads
    /// it, as the image's own would be.
    #[test]
    fn an_alpha_image_cut_off_is_refused_before_decoding() {
        let (hvcc, data) = coded();
        let len = data.len() as u32;
        let file = heic(
            &[
                Picture {
                    id: 1,
                    size: (64, 64),
                    auxiliary: None,
                    extents: vec![(0, len)],
                },
                Picture {
                    id: 2,
                    size: (64, 64),
                    auxiliary: Some(ALPHA),
                    extents: vec![(len, len)],
                },
            ],
            &hvcc,
            &data,
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cut-alpha.heic");
        std::fs::write(&path, file).unwrap();
        let mut heic = HeicFile::open(&path).unwrap();
        let error = heic.stored().unwrap_err().to_string();
        assert!(error.contains("missing or cut off"), "{error}");
    }

    /// Pictures may share their stored data, as a grid's identical tiles may:
    /// it is read, and counted against the file's size, once.
    #[test]
    fn pictures_sharing_their_data_are_read_once() {
        let (hvcc, mut data) = coded();
        // A filler NAL unit (type 38) makes the data most of the file.
        data.extend(4002u32.to_be_bytes());
        data.extend([38 << 1, 1]);
        data.extend([0xff; 4000]);
        let extents = vec![(0, data.len() as u32)];
        let file = heic(
            &[
                Picture {
                    id: 1,
                    size: (64, 64),
                    auxiliary: None,
                    extents: extents.clone(),
                },
                Picture {
                    id: 2,
                    size: (64, 64),
                    auxiliary: Some(ALPHA),
                    extents,
                },
            ],
            &hvcc,
            &data,
        );
        assert!(2 * data.len() > file.len());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.heic");
        std::fs::write(&path, file).unwrap();
        let mut heic = HeicFile::open(&path).unwrap();
        heic.stored().unwrap();
        heic.coded_within().unwrap();
        // When an ICC-only HDR primary requires VUI validation (`Some(vui)`) while
        // the alpha sharing its extents does not (`None`), the shared extents must
        // still be counted once against the file's byte budget.
        let vui = heic.vui.expect("metadata.heic SPS VUI");
        let pictures = heic.pictures.clone();
        heic.coded_in(&pictures, Some(vui)).unwrap();
    }

    /// Extents that repeat one stretch of the file make an item larger than
    /// the file: refused once more than the file is read, not after reading
    /// gigabytes.
    #[test]
    fn a_picture_whose_data_repeats_past_the_files_size_is_refused() {
        let (hvcc, data) = coded();
        let extents = vec![(0, data.len() as u32); 4096];
        let file = heic(
            &[Picture {
                id: 1,
                size: (64, 64),
                auxiliary: None,
                extents,
            }],
            &hvcc,
            &data,
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repeats.heic");
        std::fs::write(&path, file).unwrap();
        let mut heic = HeicFile::open(&path).unwrap();
        let error = heic.coded_within().unwrap_err().to_string();
        assert!(error.contains("larger than the file"), "{error}");
    }

    #[test]
    fn a_clean_aperture_outside_the_picture_is_refused() {
        for p in [
            clap((17, 1), (12, 1), (0, 1), (0, 1)),
            clap((8, 1), (8, 1), (5, 1), (0, 1)),
            clap((8, 1), (8, 1), (0, 1), (-3, 1)),
            clap((0, 1), (8, 1), (0, 1), (0, 1)),
        ] {
            assert!(crop(&[&p], 16, 12).is_err(), "{p:?}");
        }
    }
}
