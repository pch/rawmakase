//! A SilverFast HDR scan's declaration of linear samples, from the file to the
//! pixels Develop, previews and Auto read. Every fixture is synthetic: a TIFF
//! written here with the tags and XMP SilverFast writes.
use crate::raster::{decode, open};
use rawmakase_cancel::Cancel;
use rawmakase_model::camera_profiles::RGB_TO_PRO;
use rawmakase_model::color::{mul, srgb_decode, srgb_encode};
use std::path::{Path, PathBuf};

/// The samples of every fixture: a grey-orange negative's 20%, 10% and 5% of
/// the white, above sRGB's linear segment, where its curve and linear light
/// differ most; the right half one 16-bit code higher in every channel.
const SAMPLES: [u16; 3] = [13107, 6554, 3277];
const WIDTH: u32 = 8;
const HEIGHT: u32 = 4;

/// SilverFast 9's top-level facts about an HDR scan of a negative.
const MARKED: &str = r#"Silverfast:HDRScan="Yes" Silverfast:Gamma="1" Silverfast:GammaMakernotes="1" Silverfast:Negative="Yes""#;
const SILVERFAST: &str = "SilverFast 9.2.9 bd23353e01 (Jun 11 2026)";

/// An XMP packet whose image description has `attributes` in SilverFast's
/// namespace, `LSI/`, and `elements` inside it.
fn xmp(attributes: &str, elements: &str) -> String {
    format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:Silverfast="LSI/" {attributes}>{elements}</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#
    )
}

/// What a scan file holds beside its pixels.
#[derive(Clone, Default)]
struct Scan<'a> {
    software: Option<&'a str>,
    xmp: Option<String>,
    icc: Option<Vec<u8>>,
    /// A second page: a full-size 16-bit infrared channel, as HDRi files have.
    ir_page: bool,
    /// A fourth sample per pixel: infrared kept with the colour.
    ir_sample: bool,
}

impl Scan<'_> {
    fn marked() -> Self {
        Self {
            software: Some(SILVERFAST),
            xmp: Some(xmp(MARKED, "")),
            ..Default::default()
        }
    }
}

/// The 16-bit RGB samples of every fixture, row by row.
fn rgb16() -> Vec<u16> {
    (0..WIDTH * HEIGHT)
        .flat_map(|i| {
            let up = u16::from(i % WIDTH >= WIDTH / 2);
            SAMPLES.map(|s| s + up)
        })
        .collect()
}

/// A TIFF of `rgb16` with what `scan` says, in a folder of its own.
fn write(scan: &Scan<'_>) -> (tempfile::TempDir, PathBuf) {
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scan.tif");
    let mut tiff = TiffEncoder::new(std::fs::File::create(&path).unwrap()).unwrap();
    let samples = rgb16();
    macro_rules! page {
        ($image:expr, $data:expr) => {{
            let mut image = $image;
            let tags = image.encoder();
            if let Some(software) = scan.software {
                tags.write_tag(Tag::Software, software).unwrap();
            }
            if let Some(xmp) = &scan.xmp {
                tags.write_tag(Tag::Unknown(700), xmp.as_bytes()).unwrap();
            }
            if let Some(icc) = &scan.icc {
                tags.write_tag(Tag::IccProfile, &icc[..]).unwrap();
            }
            image.write_data($data).unwrap();
        }};
    }
    if scan.ir_sample {
        let rgbi: Vec<u16> = samples
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 65535])
            .collect();
        page!(
            tiff.new_image::<colortype::RGBA16>(WIDTH, HEIGHT).unwrap(),
            &rgbi
        );
    } else {
        page!(
            tiff.new_image::<colortype::RGB16>(WIDTH, HEIGHT).unwrap(),
            &samples
        );
    }
    if scan.ir_page {
        let ir = vec![65535u16; (WIDTH * HEIGHT) as usize];
        tiff.new_image::<colortype::Gray16>(WIDTH, HEIGHT)
            .unwrap()
            .write_data(&ir)
            .unwrap();
    }
    (dir, path)
}

/// Linear ProPhoto of 16-bit samples `s` in sRGB's primaries, as linear light or
/// through sRGB's curve.
fn expected(s: [u16; 3], linear: bool) -> [f32; 3] {
    let v = s.map(|v| f32::from(v) / 65535.);
    mul(RGB_TO_PRO, if linear { v } else { v.map(srgb_decode) })
}

/// How far the opened `path` is from its samples' light as linear light or
/// through sRGB's curve, and its metadata says which it was read as.
fn max_error(path: &Path, linear: bool) -> f32 {
    let im = open(path, Cancel::NEVER).unwrap();
    assert_eq!(im.metadata.linear_scan, linear, "{}", path.display());
    assert_eq!(
        super::metadata(path).unwrap().linear_scan,
        linear,
        "{}",
        path.display()
    );
    let mut worst = 0f32;
    for (i, p) in im.pixels.iter().enumerate() {
        let up = u16::from(i as u32 % WIDTH >= WIDTH / 2);
        let want = expected(SAMPLES.map(|s| s + up), linear);
        for c in 0..3 {
            worst = worst.max((p[c] - want[c]).abs());
        }
    }
    worst
}

/// The bug: a scan SilverFast declares linear opens as linear light, not through
/// sRGB's curve, keeping every 16-bit code.
#[test]
fn a_scan_silverfast_declares_linear_opens_as_linear_light() {
    let (_dir, path) = write(&Scan::marked());
    let error = max_error(&path, true);
    assert!(error < 5e-4, "{error} from linear light");
    let im = open(&path, Cancel::NEVER).unwrap();
    let (left, right) = (im.pixels[0], im.pixels[WIDTH as usize - 1]);
    assert!(
        (0..3).all(|c| right[c] > left[c]),
        "one code up is lost: {left:?} {right:?}"
    );
}

/// The Library's preview of it shows the same light Develop opens: sRGB-encoded
/// linear light, read by the same rule.
#[test]
fn its_preview_shows_the_same_light() {
    let (_dir, path) = write(&Scan::marked());
    let shown = decode(&path).unwrap();
    let opened = open(&path, Cancel::NEVER).unwrap();
    assert_eq!(
        shown,
        super::linear_pro_photo_to_srgb(&opened.pixels, opened.width, opened.height)
    );
    assert_eq!(super::decode_reaching(&path, 2).unwrap(), shown);
    let rgb = mul(
        rawmakase_model::camera_profiles::PRO_TO_RGB,
        expected(SAMPLES, true),
    );
    let want = rgb.map(|v| (srgb_encode(v) * 255.).round() as i32);
    let got = shown.get_pixel(0, 0).0.map(i32::from);
    assert!(
        (0..3).all(|c| (got[c] - want[c]).abs() <= 1),
        "{got:?} vs {want:?}"
    );
}

/// A scan's infrared, as a page of its own or as a fourth sample, changes nothing
/// of its colour: it is never alpha or a colour plane.
#[test]
fn infrared_changes_nothing_of_the_colour() {
    let (_a, plain) = write(&Scan::marked());
    let (_b, paged) = write(&Scan {
        ir_page: true,
        ..Scan::marked()
    });
    let (_c, sampled) = write(&Scan {
        ir_sample: true,
        ..Scan::marked()
    });
    let pixels = |path: &Path| open(path, Cancel::NEVER).unwrap().pixels.to_vec();
    assert_eq!(pixels(&paged), pixels(&plain));
    assert_eq!(pixels(&sampled), pixels(&plain));
    assert_eq!(decode(&paged).unwrap(), decode(&plain).unwrap());
    assert_eq!(decode(&sampled).unwrap(), decode(&plain).unwrap());
    assert!(max_error(&plain, true) < 5e-4);
}

/// Everything but a well-formed declaration on an untagged 16-bit RGB TIFF
/// SilverFast wrote opens as it did: through sRGB's curve.
#[test]
fn anything_else_opens_as_before() {
    let not = |name: &str, scan: Scan<'_>| {
        let (_dir, path) = write(&scan);
        let error = max_error(&path, false);
        assert!(error < 5e-4, "{name}: {error} from sRGB");
    };
    not("unmarked", Scan::default());
    not(
        "no software",
        Scan {
            software: None,
            ..Scan::marked()
        },
    );
    not(
        "another program's",
        Scan {
            software: Some("Adobe Photoshop 25.0 (Windows)"),
            ..Scan::marked()
        },
    );
    not(
        "not HDR",
        Scan {
            xmp: Some(xmp(r#"Silverfast:HDRScan="No" Silverfast:Gamma="1""#, "")),
            ..Scan::marked()
        },
    );
    not(
        "gamma 2.2",
        Scan {
            xmp: Some(xmp(
                r#"Silverfast:HDRScan="Yes" Silverfast:Gamma="2.2""#,
                "",
            )),
            ..Scan::marked()
        },
    );
    not(
        "no gamma",
        Scan {
            xmp: Some(xmp(r#"Silverfast:HDRScan="Yes""#, "")),
            ..Scan::marked()
        },
    );
    not(
        "maker notes say otherwise",
        Scan {
            xmp: Some(xmp(
                r#"Silverfast:HDRScan="Yes" Silverfast:Gamma="1" Silverfast:GammaMakernotes="2.2""#,
                "",
            )),
            ..Scan::marked()
        },
    );
    not(
        "malformed",
        Scan {
            xmp: Some(xmp(MARKED, "<unclosed>")),
            ..Scan::marked()
        },
    );
    not(
        "another namespace",
        Scan {
            xmp: Some(xmp(MARKED, "").replace("\"LSI/\"", "\"http://example.com/\"")),
            ..Scan::marked()
        },
    );
    // Two descriptions that disagree.
    let second = r#"</rdf:Description><rdf:Description rdf:about="" xmlns:Silverfast="LSI/" Silverfast:HDRScan="No">"#;
    not(
        "contradictory",
        Scan {
            xmp: Some(xmp(MARKED, second)),
            ..Scan::marked()
        },
    );
    // The settings snapshot is never read: it says linear, the file's facts don't.
    let snapshot = r#"Silverfast:HDRScan="No" Silverfast:Gamma="2.2" Silverfast:OriginalScanFrame="&lt;General_HdrMode&gt;TRUE&lt;/General_HdrMode&gt;&lt;GammaOut&gt;1.000000&lt;/GammaOut&gt;""#;
    not(
        "a snapshot saying linear",
        Scan {
            xmp: Some(xmp(snapshot, "")),
            ..Scan::marked()
        },
    );
}

/// An 8-bit scan and a greyscale one, marked as an HDR scan is, open as before:
/// the declaration is of 16-bit colour scans.
#[test]
fn eight_bit_and_grey_scans_open_as_before() {
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;
    let dir = tempfile::tempdir().unwrap();
    let marked = xmp(MARKED, "");
    let tags = |tags: &mut tiff::encoder::DirectoryEncoder<'_, _, _>| {
        tags.write_tag(Tag::Software, SILVERFAST).unwrap();
        tags.write_tag(Tag::Unknown(700), marked.as_bytes())
            .unwrap();
    };
    let eight = dir.path().join("eight.tif");
    let mut tiff = TiffEncoder::new(std::fs::File::create(&eight).unwrap()).unwrap();
    let mut image = tiff.new_image::<colortype::RGB8>(1, 1).unwrap();
    tags(image.encoder());
    image.write_data(&[51, 26, 13]).unwrap();
    let grey = dir.path().join("grey.tif");
    let mut tiff = TiffEncoder::new(std::fs::File::create(&grey).unwrap()).unwrap();
    let mut image = tiff.new_image::<colortype::Gray16>(1, 1).unwrap();
    tags(image.encoder());
    image.write_data(&[13107]).unwrap();
    let pixel = |path: &Path| {
        let im = open(path, Cancel::NEVER).unwrap();
        assert!(!im.metadata.linear_scan);
        im.pixels[0]
    };
    let want = mul(
        RGB_TO_PRO,
        [51u8, 26, 13].map(|v| srgb_decode(f32::from(v) / 255.)),
    );
    let got = pixel(&eight);
    assert!((0..3).all(|c| (got[c] - want[c]).abs() < 5e-4), "{got:?}");
    let want = srgb_decode(0.2);
    let got = pixel(&grey);
    assert!((0..3).all(|c| (got[c] - want).abs() < 5e-4), "{got:?}");
}

/// An embedded profile says what the samples are, whatever the XMP says: an sRGB
/// profile decodes through sRGB's curve.
#[test]
fn an_embedded_profile_keeps_precedence() {
    let srgb = moxcms::ColorProfile::new_srgb().encode().unwrap();
    let (_dir, path) = write(&Scan {
        icc: Some(srgb),
        ..Scan::marked()
    });
    let error = max_error(&path, false);
    assert!(error < 5e-4, "{error} from its sRGB profile");
}

/// The declaration is read as SilverFast writes it, as attributes, and as XMP
/// also allows, as elements; the settings snapshot that contradicts it (8 bits,
/// no HDR, an output gamma of 2.2) is never read.
#[test]
fn the_facts_read_as_elements_too_and_the_snapshot_is_ignored() {
    let snapshot = r#"Silverfast:OriginalScanFrame="&lt;General_Bitdepth&gt;8&lt;/General_Bitdepth&gt;&lt;General_HdrMode&gt;FALSE&lt;/General_HdrMode&gt;&lt;GammaOut&gt;2.200000&lt;/GammaOut&gt;""#;
    let (_a, attributes) = write(&Scan {
        xmp: Some(xmp(&format!("{MARKED} {snapshot}"), "")),
        ..Scan::marked()
    });
    assert!(max_error(&attributes, true) < 5e-4);
    let elements =
        "<Silverfast:HDRScan>Yes</Silverfast:HDRScan><Silverfast:Gamma>1</Silverfast:Gamma>";
    let (_b, elements) = write(&Scan {
        xmp: Some(xmp("", elements)),
        ..Scan::marked()
    });
    assert!(max_error(&elements, true) < 5e-4);
}

/// A declaration in metadata larger than any SilverFast writes (its packet,
/// settings snapshot included, is about 150 KB) isn't read: the XMP or `Software`
/// tag is refused by its size before it is read, and the file opens as before.
#[test]
fn oversized_metadata_is_not_read() {
    let padding = " ".repeat(5 << 20);
    let (_a, xmp) = write(&Scan {
        xmp: Some(xmp(MARKED, &padding)),
        ..Scan::marked()
    });
    assert!(max_error(&xmp, false) < 5e-4);
    let software = format!("{SILVERFAST}{padding}");
    let (_b, long) = write(&Scan {
        software: Some(&software),
        ..Scan::marked()
    });
    assert!(max_error(&long, false) < 5e-4);
}

/// Only the packet's own RDF counts: one nested in another element (a settings
/// snapshot written as XML rather than escaped) is not the image's declaration.
#[test]
fn a_nested_rdf_is_not_the_declaration() {
    let packet = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:s="LSI/" xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><s:OriginalScanFrame><rdf:RDF><rdf:Description s:HDRScan="Yes" s:Gamma="1"/></rdf:RDF></s:OriginalScanFrame></x:xmpmeta>"#;
    let (_dir, path) = write(&Scan {
        xmp: Some(packet.into()),
        ..Scan::marked()
    });
    assert!(max_error(&path, false) < 5e-4);
    // The packet's root RDF, without the wrapper, is read.
    let bare = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:s="LSI/" s:HDRScan="Yes" s:Gamma="1"/></rdf:RDF>"#;
    let (_dir, path) = write(&Scan {
        xmp: Some(bare.into()),
        ..Scan::marked()
    });
    assert!(max_error(&path, true) < 5e-4);
}

/// A file that says it has an ICC profile, even one whose bytes can't be read (its
/// tag points past the end of the file), opens as before: the declaration applies
/// only to a file without one.
#[test]
fn a_profile_tag_whose_bytes_dont_read_still_keeps_precedence() {
    let (_dir, path) = write(&Scan {
        icc: Some(vec![0; 64]),
        ..Scan::marked()
    });
    let mut bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..4], b"II*\0");
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let entries = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
    let past_the_end = (bytes.len() as u32 + 4096).to_le_bytes();
    let icc = (0..entries)
        .map(|i| ifd + 2 + 12 * i)
        .find(|at| u16::from_le_bytes(bytes[*at..*at + 2].try_into().unwrap()) == 34675)
        .expect("the ICC tag");
    bytes[icc + 8..icc + 12].copy_from_slice(&past_the_end);
    std::fs::write(&path, bytes).unwrap();
    assert!(max_error(&path, false) < 5e-4);
}

/// An ICC tag of a field type the TIFF reader doesn't know, which it drops from the
/// directory it reads, still says the file has a profile: it opens as before.
#[test]
fn a_profile_tag_of_an_unknown_type_still_keeps_precedence() {
    let (_dir, path) = write(&Scan {
        icc: Some(vec![0; 64]),
        ..Scan::marked()
    });
    let mut bytes = std::fs::read(&path).unwrap();
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let entries = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
    let icc = (0..entries)
        .map(|i| ifd + 2 + 12 * i)
        .find(|at| u16::from_le_bytes(bytes[*at..*at + 2].try_into().unwrap()) == 34675)
        .expect("the ICC tag");
    bytes[icc + 2..icc + 4].copy_from_slice(&65535u16.to_le_bytes());
    std::fs::write(&path, bytes).unwrap();
    assert!(max_error(&path, false) < 5e-4);
}
