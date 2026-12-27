use super::*;
use crate::catalog::PhotoId;
use crate::metadata::{LangAlt, TextField, Value};

fn xmp(description: &str, body: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
          xmlns:xmp="http://ns.adobe.com/xap/1.0/" {description}>{body}</rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}
/// A tiny JPEG with `packet` as its XMP.
fn jpeg_with(packet: &str) -> Result<Vec<u8>> {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(
        &[0u8; 3],
        1,
        1,
        image::ExtendedColorType::Rgb8,
    )?;
    let mut payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    payload.extend_from_slice(packet.as_bytes());
    let mut out = jpeg[..2].to_vec();
    out.extend([0xff, 0xe1]);
    out.extend(((payload.len() + 2) as u16).to_be_bytes());
    out.extend(payload);
    out.extend_from_slice(&jpeg[2..]);
    Ok(out)
}
fn title(cat: &Catalog, id: PhotoId) -> Result<Option<Value<LangAlt>>> {
    Ok(cat.descriptive(id)?.title)
}
fn set(text: &str) -> Option<Value<LangAlt>> {
    Some(Value::Set(LangAlt::new(text)))
}
fn id_of(cat: &Catalog, name: &str) -> Result<PhotoId> {
    Ok(cat
        .photos()?
        .into_iter()
        .find(|p| p.filename == name)
        .map(|p| p.id)
        .unwrap())
}

#[test]
fn folder_import_reads_sidecars_by_digikams_names_and_the_jpegs_own_xmp() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    let w = |name: &str, bytes: &[u8]| std::fs::write(folder.join(name), bytes);
    // A RAW with both sidecars: digiKam's NEF.xmp wins.
    w("A.NEF", b"synthetic raw a")?;
    w(
        "A.NEF.xmp",
        xmp(r#"dc:title="From A.NEF.xmp""#, "").as_bytes(),
    )?;
    w("A.xmp", xmp(r#"dc:title="From A.xmp""#, "").as_bytes())?;
    // A RAW+JPEG pair: B.xmp is the RAW's; the JPEG reads its own XMP and
    // B.JPG.xmp, field by field.
    w("B.NEF", b"synthetic raw b")?;
    w("B.xmp", xmp(r#"dc:title="RAW's""#, "").as_bytes())?;
    w(
        "B.JPG",
        &jpeg_with(&xmp(
            r#"dc:title="Embedded" xmp:Rating="2""#,
            "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">Embedded caption</rdf:li></rdf:Alt></dc:description>\
             <dc:rights><rdf:Alt><rdf:li xml:lang=\"x-default\">© Embedded</rdf:li></rdf:Alt></dc:rights>",
        ))?,
    )?;
    w(
        "B.JPG.xmp",
        xmp(
            r#"dc:title="Sidecar""#,
            "<dc:description><rdf:Alt/></dc:description>",
        )
        .as_bytes(),
    )?;
    // Malformed sidecar is reported, and the rest goes on.
    w("C.NEF", b"synthetic raw c")?;
    w("C.NEF.xmp", b"<x:xmpmeta><rdf:RDF>")?;
    // With default RAW+JPEG pairing, B.JPG pairs onto B.NEF as a sidecar.
    let mut paired_cat = Catalog::create(&dir.path().join("Paired.rawmakase"))?;
    let (paired_added, _) = paired_cat.add_folder_with(&folder, &Default::default())?;
    assert_eq!(paired_added, 3);
    let b_paired = paired_cat
        .photos()?
        .into_iter()
        .find(|p| p.filename == "B.NEF")
        .unwrap();
    assert_eq!(b_paired.sidecars, ["JPG"]);
    // With treat_jpeg_separate = true, B.JPG is imported as an independent
    // photo and reads its own XMP and B.JPG.xmp field by field.
    let separate_defaults =
        crate::catalog::NewPhotoDefaults::default().with_treat_jpeg_separate(true);
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    let (added, report) = cat.add_folder_with(&folder, &separate_defaults)?;
    // Photos are kept by their canonical paths.
    let folder = folder.canonicalize()?;
    assert_eq!(added, 4);
    let (a, b_raw, b_jpg) = (
        id_of(&cat, "A.NEF")?,
        id_of(&cat, "B.NEF")?,
        id_of(&cat, "B.JPG")?,
    );
    assert_eq!(title(&cat, a)?, set("From A.NEF.xmp"));
    assert_eq!(report.ignored, [folder.join("A.xmp")]);
    assert_eq!(title(&cat, b_raw)?, set("RAW's"));
    let jpg = cat.descriptive(b_jpg)?;
    assert_eq!(jpg.title, set("Sidecar"));
    assert_eq!(jpg.caption, Some(Value::Cleared));
    assert_eq!(jpg.copyright, set("© Embedded"));
    assert_eq!(
        cat.photos()?.iter().find(|p| p.id == b_jpg).unwrap().rating,
        2
    );
    assert_eq!(report.unreadable.len(), 1);
    assert_eq!(report.unreadable[0].0, folder.join("C.NEF.xmp"));
    assert_eq!(
        report.summary().as_deref(),
        Some("1 sidecar could not be read · 1 sidecar ignored")
    );
    // Adding the folder again reads nothing of photos already there.
    std::fs::write(folder.join("A.NEF.xmp"), xmp(r#"dc:title="Changed""#, ""))?;
    cat.add_folder_with(&folder, &separate_defaults)?;
    assert_eq!(title(&cat, a)?, set("From A.NEF.xmp"));
    Ok(())
}

#[test]
fn read_metadata_from_files_overwrites_what_the_file_has_and_skips_copies() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("A.NEF"), b"synthetic raw")?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let id = id_of(&cat, "A.NEF")?;
    cat.set_text(&[id], TextField::Title, "My edit")?;
    cat.set_text(&[id], TextField::Caption, "My caption")?;
    let copy = cat.create_virtual_copy(id)?;
    std::fs::write(
        folder.join("A.NEF.xmp"),
        xmp(
            r#"dc:title="From the file" xmp:Rating="5""#,
            "<dc:subject><rdf:Bag><rdf:li>Read</rdf:li></rdf:Bag></dc:subject>",
        ),
    )?;
    let report = cat.read_metadata_from_files(&[id, copy])?;
    assert_eq!(report, SidecarReport::default());
    assert_eq!(title(&cat, id)?, set("From the file"));
    // A field the file lacks keeps the edit.
    assert_eq!(cat.descriptive(id)?.caption, set("My caption"));
    assert_eq!(cat.keywords(id)?[0].name, "Read");
    // The copy keeps its own.
    assert_eq!(title(&cat, copy)?, set("My edit"));
    assert!(cat.keywords(copy)?.is_empty());
    Ok(())
}

#[test]
fn utf16_sidecars_are_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("A.NEF");
    std::fs::write(&file, b"synthetic raw")?;
    let text = xmp(r#"dc:title="Zażółć""#, "");
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(dir.path().join("A.NEF.xmp"), bytes)?;
    let (read, report) = read_file(&file, |_| None);
    assert_eq!(report, SidecarReport::default());
    assert_eq!(read.unwrap().descriptive.title, set("Zażółć"));
    Ok(())
}

#[test]
fn a_photo_whose_values_cant_be_written_is_reported_and_the_rest_imported() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("A.NEF"), b"synthetic raw a")?;
    std::fs::write(folder.join("B.NEF"), b"synthetic raw b")?;
    cat.add_folder(&folder)?;
    let (a, b) = (id_of(&cat, "A.NEF")?, id_of(&cat, "B.NEF")?);
    let bad = crate::xmp::descriptive::Read {
        // Not a date the catalog can sort by.
        capture: Some(crate::metadata::Capture {
            captured: "garbage".into(),
            subsec: None,
            offset: None,
        }),
        title: set("Bad"),
        ..Default::default()
    };
    let good = crate::xmp::descriptive::Read {
        title: set("Good"),
        ..Default::default()
    };
    let report = cat.apply_file_metadata(
        &[
            (a, folder.join("A.NEF.xmp"), bad.into()),
            (b, folder.join("B.NEF.xmp"), good.into()),
        ],
        &[],
        crate::catalog::Merge::FillEmpty,
        None,
    )?;
    assert_eq!(report.unreadable.len(), 1);
    assert_eq!(title(&cat, a)?, None);
    assert_eq!(title(&cat, b)?, set("Good"));
    Ok(())
}

#[test]
fn read_metadata_from_files_keeps_the_note() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("A.NEF"), b"synthetic raw a")?;
    cat.add_folder(&folder)?;
    let a = id_of(&cat, "A.NEF")?;
    cat.set_note(&[a], "Client asked for a warmer version")?;
    let read = crate::xmp::descriptive::Read {
        title: set("From the file"),
        ..Default::default()
    };
    cat.apply_file_metadata(
        &[(a, folder.join("A.NEF.xmp"), read.into())],
        &[],
        crate::catalog::Merge::Overwrite,
        None,
    )?;
    assert_eq!(title(&cat, a)?, set("From the file"));
    assert_eq!(cat.note(a)?, "Client asked for a warmer version");
    Ok(())
}

#[test]
fn jpeg_fill_bytes_before_a_marker_are_skipped() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut jpeg = jpeg_with(&xmp(r#"dc:title="Filled""#, ""))?;
    // Fill bytes before the XMP segment's marker.
    jpeg.splice(2..2, [0xff, 0xff, 0xff]);
    let file = dir.path().join("A.JPG");
    std::fs::write(&file, jpeg)?;
    let (read, _) = read_file(&file, |_| None);
    assert_eq!(read.unwrap().descriptive.title, set("Filled"));
    Ok(())
}

#[test]
fn defaults_fill_only_what_neither_file_nor_sidecar_has() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("A.NEF"), b"synthetic raw a")?;
    std::fs::write(folder.join("B.NEF"), b"synthetic raw b")?;
    std::fs::write(
        folder.join("B.NEF.xmp"),
        xmp(
            "",
            "<dc:creator><rdf:Seq><rdf:li>From sidecar</rdf:li></rdf:Seq></dc:creator>",
        ),
    )?;
    let mut cat = Catalog::create_reading(
        &dir.path().join("Photos.rawmakase"),
        crate::catalog::FileReaders {
            camera_exif: crate::exif::read,
            raw_xmp: |_| None,
        },
    )?;
    let defaults = crate::catalog::NewPhotoDefaults::new(crate::catalog::MetadataDefaults {
        creator: "Default Creator".into(),
        copyright: "© Default".into(),
    });
    cat.add_folder_with(&folder, &defaults)?;
    let (a, b) = (id_of(&cat, "A.NEF")?, id_of(&cat, "B.NEF")?);
    assert_eq!(
        cat.descriptive(a)?.creator,
        Some(Value::Set(vec!["Default Creator".into()]))
    );
    assert_eq!(cat.descriptive(a)?.copyright, set("© Default"));
    assert_eq!(
        cat.descriptive(b)?.creator,
        Some(Value::Set(vec!["From sidecar".into()]))
    );
    Ok(())
}

/// A little-endian TIFF whose only directory holds `packet` as its XMP (tag 700).
fn tiff_with(packet: &str) -> Vec<u8> {
    let mut tiff = b"II*\0".to_vec();
    tiff.extend(8u32.to_le_bytes());
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(700u16.to_le_bytes());
    tiff.extend(crate::tiff::kind::BYTE.to_le_bytes());
    tiff.extend((packet.len() as u32).to_le_bytes());
    tiff.extend(26u32.to_le_bytes());
    tiff.extend(0u32.to_le_bytes());
    tiff.extend(packet.as_bytes());
    tiff
}
/// A tiny PNG with `packet` as its XMP, in an "XML:com.adobe.xmp" iTXt chunk.
fn png_with(packet: &str) -> Result<Vec<u8>> {
    use image::ImageEncoder as _;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(
        &[0u8; 3],
        1,
        1,
        image::ExtendedColorType::Rgb8,
    )?;
    let mut chunk = b"iTXt".to_vec();
    chunk.extend(b"XML:com.adobe.xmp\0\0\0\0\0");
    chunk.extend(packet.as_bytes());
    let crc = !chunk.iter().fold(!0u32, |mut crc, &byte| {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
        crc
    });
    let iend = png.len() - 12;
    let mut out = png[..iend].to_vec();
    out.extend(((chunk.len() - 4) as u32).to_be_bytes());
    out.extend(chunk);
    out.extend(crc.to_be_bytes());
    out.extend_from_slice(&png[iend..]);
    Ok(out)
}

#[test]
fn a_files_own_xmp_is_read_by_its_extension() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let packet = xmp(r#"dc:title="Inside""#, "");
    let jpeg = jpeg_with(&packet)?;
    let tiff = tiff_with(&packet);
    let png = png_with(&packet)?;
    let title_of = |name: &str, bytes: &[u8]| -> Result<_> {
        let file = dir.path().join(name);
        std::fs::write(&file, bytes)?;
        let (read, report) = read_file(&file, |_| None);
        assert!(report.unreadable.is_empty(), "{name}: {report:?}");
        Ok(read.and_then(|r| r.descriptive.title))
    };
    for name in ["A.jpg", "B.JPG", "C.jpeg", "D.JPEG"] {
        assert_eq!(title_of(name, &jpeg)?, set("Inside"), "{name}");
    }
    for name in ["E.tif", "F.TIF", "G.tiff", "H.TIFF", "I.dng", "J.DNG"] {
        assert_eq!(title_of(name, &tiff)?, set("Inside"), "{name}");
    }
    for name in ["K.png", "L.PNG"] {
        assert_eq!(title_of(name, &png)?, set("Inside"), "{name}");
    }
    // A compressed one, which the XMP standard does not allow, is passed over.
    let mut compressed = png;
    let flag = compressed
        .windows(18)
        .position(|w| w == b"XML:com.adobe.xmp\0")
        .unwrap()
        + 18;
    compressed[flag] = 1;
    assert_eq!(title_of("K2.png", &compressed)?, None);
    // Nor is a JPEG's or a TIFF's under another extension.
    assert_eq!(title_of("M.webp", &jpeg)?, None);
    assert_eq!(title_of("N.NEF", &tiff)?, None);
    Ok(())
}

fn formats_fixture(name: &str, dir: &Path) -> Result<PathBuf> {
    let from = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/data/formats")
        .join(name);
    let file = dir.join(name);
    std::fs::copy(from, &file)?;
    Ok(file)
}

#[test]
fn webp_avif_heif_and_jxl_files_own_xmp_is_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // metadata-brob.jxl has its "xml " box brotli-compressed, as cjxl writes
    // by default.
    for name in [
        "metadata.webp",
        "metadata.avif",
        "metadata.heic",
        "metadata.jxl",
        "metadata-brob.jxl",
    ] {
        let file = formats_fixture(name, dir.path())?;
        let (read, report) = read_file(&file, |_| None);
        assert!(report.unreadable.is_empty(), "{name}: {report:?}");
        assert_eq!(
            read.and_then(|r| r.descriptive.title),
            set("Fixture title"),
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn an_avifs_xmp_item_over_16_mib_is_not_read() -> Result<()> {
    use rawmakase_interop::isobmff::Heif;
    let dir = tempfile::tempdir()?;
    let file = formats_fixture("metadata.avif", dir.path())?;
    let mut bytes = std::fs::read(&file)?;
    let heif = Heif::read(&mut std::io::Cursor::new(&bytes)).unwrap();
    let xmp = heif
        .describing(*b"cdsc", heif.primary)
        .into_iter()
        .find(|id| heif.item(*id).unwrap().content_type == "application/rdf+xml")
        .unwrap();
    let (offset, len) = heif.extent(xmp).unwrap();
    // Point the XMP item at a copy of its packet at the end of the file,
    // padded with spaces past 16 MiB: still a readable packet, but too big.
    let mut location = (offset as u32).to_be_bytes().to_vec();
    location.extend((len as u32).to_be_bytes());
    let at = bytes
        .windows(8)
        .position(|w| w == location.as_slice())
        .unwrap();
    let big = (16 << 20) + 1;
    let mut packet = bytes[offset as usize..(offset + len) as usize].to_vec();
    packet.resize(big, b' ');
    let end = bytes.len() as u32;
    bytes[at..at + 4].copy_from_slice(&end.to_be_bytes());
    bytes[at + 4..at + 8].copy_from_slice(&(big as u32).to_be_bytes());
    bytes.extend(packet);
    std::fs::write(&file, bytes)?;
    // Skipped unread, as a WebP chunk or JPEG XL box that size is.
    let (read, report) = read_file(&file, |_| None);
    assert!(report.unreadable.is_empty(), "{report:?}");
    assert_eq!(read.and_then(|r| r.descriptive.title), None);
    Ok(())
}

#[test]
fn webp_avif_heif_and_jxl_files_without_xmp_read_nothing_and_are_not_unreadable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for name in [
        "animated.webp",
        "ten-bit.avif",
        "grid.heic",
        "sixteen-bit.jxl",
    ] {
        let file = formats_fixture(name, dir.path())?;
        let (read, report) = read_file(&file, |_| None);
        assert!(report.unreadable.is_empty(), "{name}: {report:?}");
        assert_eq!(read.and_then(|r| r.descriptive.title), None, "{name}");
    }
    Ok(())
}

/// The camera's own Artist and Copyright, as the app's reader finds them
/// (a CR3's, which the catalog can't read itself), keep the defaults out;
/// a camera without them gets the defaults (#671).
#[test]
fn defaults_give_way_to_the_camera_exif_the_apps_reader_finds() -> Result<()> {
    use crate::exif::{CameraExif, Field, tag};
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("A.CR3"), b"synthetic raw a")?;
    std::fs::write(folder.join("B.CR3"), b"synthetic raw b")?;
    std::fs::write(folder.join("C.CR3"), b"synthetic raw c")?;
    fn reader(path: &Path) -> Option<CameraExif> {
        let main = match path.file_name()?.to_str()? {
            "A.CR3" => vec![
                Field::ascii(tag::ARTIST, "Ann Example"),
                Field::ascii(tag::COPYRIGHT, "Ann Example 2024"),
            ],
            // Canon writes them blank when the camera has none.
            "B.CR3" => vec![
                Field::ascii(tag::ARTIST, ""),
                Field::ascii(tag::COPYRIGHT, ""),
            ],
            _ => return None,
        };
        Some(CameraExif {
            main,
            ..Default::default()
        })
    }
    let mut cat = Catalog::create_reading(
        &dir.path().join("Photos.rawmakase"),
        crate::catalog::FileReaders {
            camera_exif: reader,
            raw_xmp: |_| None,
        },
    )?;
    let defaults = crate::catalog::NewPhotoDefaults::new(crate::catalog::MetadataDefaults {
        creator: "Default Creator".into(),
        copyright: "© Default".into(),
    });
    cat.add_folder_with(&folder, &defaults)?;
    let a = cat.descriptive(id_of(&cat, "A.CR3")?)?;
    assert_eq!((a.creator, a.copyright), (None, None));
    for name in ["B.CR3", "C.CR3"] {
        let d = cat.descriptive(id_of(&cat, name)?)?;
        assert_eq!(
            d.creator,
            Some(Value::Set(vec!["Default Creator".into()])),
            "{name}"
        );
        assert_eq!(d.copyright, set("© Default"), "{name}");
    }
    Ok(())
}

/// The XMP a camera embeds in a CR3, as the app's reader finds it, is read
/// like a JPEG's: its rating and title fill a new photo, below a sidecar's
/// fields, and its creator keeps the default out. Read Metadata from Files
/// reads it too; XMP that isn't text is reported (#680).
#[test]
fn a_cr3s_own_xmp_the_apps_reader_finds_is_read_below_its_sidecar() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["A.CR3", "B.CR3", "C.CR3", "D.NEF"] {
        std::fs::write(folder.join(name), b"synthetic raw")?;
    }
    std::fs::write(folder.join("B.CR3.xmp"), xmp(r#"xmp:Rating="2""#, ""))?;
    fn reader(path: &Path) -> Option<Vec<u8>> {
        match path.file_name()?.to_str()? {
            "A.CR3" | "B.CR3" => Some(
                xmp(
                    r#"xmp:Rating="4" dc:title="In camera""#,
                    "<dc:creator><rdf:Seq><rdf:li>Camera Owner</rdf:li></rdf:Seq></dc:creator>",
                )
                .into_bytes(),
            ),
            "C.CR3" => Some(vec![0xff, 0xfe, 0xfd]),
            _ => None,
        }
    }
    let mut cat = Catalog::create_reading(
        &dir.path().join("Photos.rawmakase"),
        crate::catalog::FileReaders {
            camera_exif: |_| None,
            raw_xmp: reader,
        },
    )?;
    let defaults = crate::catalog::NewPhotoDefaults::new(crate::catalog::MetadataDefaults {
        creator: "Default Creator".into(),
        copyright: String::new(),
    });
    let (_, report) = cat.add_folder_with(&folder, &defaults)?;
    assert_eq!(
        report.unreadable.iter().map(|(p, _)| p).collect::<Vec<_>>(),
        [&folder.join("C.CR3").canonicalize()?]
    );
    let rating = |name: &str| -> Result<i32> {
        let id = id_of(&cat, name)?;
        Ok(cat
            .photos()?
            .into_iter()
            .find(|p| p.id == id)
            .unwrap()
            .rating)
    };
    let (a, b) = (id_of(&cat, "A.CR3")?, id_of(&cat, "B.CR3")?);
    assert_eq!((rating("A.CR3")?, title(&cat, a)?), (4, set("In camera")));
    assert_eq!(
        cat.descriptive(a)?.creator,
        Some(Value::Set(vec!["Camera Owner".into()]))
    );
    // The sidecar's rating wins; the title it lacks is the camera's.
    assert_eq!((rating("B.CR3")?, title(&cat, b)?), (2, set("In camera")));
    assert_eq!(rating("D.NEF")?, 0);
    // Read Metadata from Files, as the app reads a file.
    let (read, report) = read_file(&folder.join("A.CR3"), reader);
    assert_eq!(report, SidecarReport::default());
    assert_eq!(read.map(|r| r.descriptive.rating), Some(Some(4)));
    // Without the app's reader, the catalog finds no XMP in a CR3.
    assert_eq!(read_file(&folder.join("A.CR3"), |_| None).0, None);
    Ok(())
}

/// A folder's listing finds the sidecars asking the file system name by name
/// finds: exact names from the listing, another case, a folder or a link
/// from the file system, and nothing where no name matches.
#[test]
fn a_listing_finds_the_sidecars_the_file_system_finds() {
    use super::{Listing, sidecars, sidecars_listed};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    for name in [
        "a.NEF",
        "a.NEF.xmp",
        "b.NEF",
        "b.XMP",
        "c.jpg",
        "c.jpg.Xmp",
        "d.NEF",
        "e.jpg",
        "f.NEF",
    ] {
        std::fs::write(d.join(name), b"x").unwrap();
    }
    // A folder where a sidecar would be: not a sidecar.
    std::fs::create_dir(d.join("e.jpg.xmp")).unwrap();
    // A link to a sidecar: one, as `is_file` follows it.
    #[cfg(unix)]
    std::os::unix::fs::symlink(d.join("a.NEF.xmp"), d.join("f.NEF.xmp")).unwrap();
    let listing = Listing::read(d).unwrap();
    for photo in ["a.NEF", "b.NEF", "c.jpg", "d.NEF", "e.jpg", "f.NEF"] {
        let file = d.join(photo);
        assert_eq!(
            sidecars_listed(&file, Some(&listing)),
            sidecars(&file),
            "{photo}"
        );
    }
    // Exact names settle; another case, a folder and a link leave it to the
    // file system; no match at all is no file.
    let settles = |name: &str| listing.settles(std::ffi::OsStr::new(name));
    assert_eq!(settles("a.NEF.xmp"), Some(true));
    assert_eq!(settles("A.nef.XMP"), None);
    assert_eq!(settles("e.jpg.xmp"), None);
    assert_eq!(settles("d.NEF.xmp"), Some(false));
    #[cfg(unix)]
    assert_eq!(settles("f.NEF.xmp"), None);
    assert!(Listing::read(&d.join("missing")).is_none());
}

fn lrt_sidecar(rating: u32, exposure: &str, temp: &str, tint: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="{rating}"
    crs:Version="15.4"
    crs:ProcessVersion="15.4"
    crs:WhiteBalance="Custom"
    crs:Temperature="{temp}"
    crs:Tint="{tint}"
    crs:Exposure2012="{exposure}"
    crs:CameraProfile="Adobe Standard"
    crs:HasCrop="True"
    crs:CropLeft="0.1" crs:CropTop="0.1" crs:CropRight="0.9" crs:CropBottom="0.9"
    crs:ChromaticAberrationB="0"
    crs:ChromaticAberrationR="0"
    crs:Defringe="0"
    crs:LensProfileChromaticAberrationScale="0"
    crs:ToneMapStrength="0">
   <crs:MaskGroupBasedCorrections>
    <rdf:Seq>
     <rdf:li>
      <rdf:Description crs:What="Correction" crs:CorrectionName="Deflicker" crs:CorrectionAmount="1" crs:LocalExposure2012="-0.25">
       <crs:CorrectionMasks>
        <rdf:Seq>
         <rdf:li crs:What="Mask/Gradient" crs:MaskBlendMode="0" crs:ZeroX="0.5" crs:ZeroY="0.5" crs:FullX="0.5" crs:FullY="0.1"/>
        </rdf:Seq>
       </crs:CorrectionMasks>
      </rdf:Description>
     </rdf:li>
    </rdf:Seq>
   </crs:MaskGroupBasedCorrections>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#
    )
}

/// Adding a folder and running Read Metadata from Files import Lightroom/Camera
/// Raw develop settings from XMP sidecars (even without `SidecarForExtension`),
/// replace existing RAWmakase edits when the sidecar has develop settings,
/// skip virtual copies, and restore cleanly via `restore_metadata_with_edits`.
#[test]
fn add_folder_and_read_metadata_from_files_import_sidecar_develop_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("sequence");
    std::fs::create_dir(&folder)?;
    let nef = folder.join("DSC_0001.NEF");
    let xmp_path = folder.join("DSC_0001.xmp");
    std::fs::write(&nef, b"synthetic nef")?;
    std::fs::write(&xmp_path, lrt_sidecar(4, "+0.75", "4034", "+20"))?;

    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    let (added, report) = cat.add_folder_with(&folder, &Default::default())?;
    assert_eq!(added, 1);
    assert_eq!(report, SidecarReport::default());
    let photo = cat.photos()?.into_iter().next().unwrap();
    assert_eq!(photo.rating, 4);
    assert!(photo.has_lightroom_edits);
    assert!(cat.has_edit(photo.id)?);
    let facts = cat.edit_facts()?;
    assert!(facts[&photo.id].adjusted);
    assert!(facts[&photo.id].cropped);

    let m = crate::camera_data::Metadata {
        make: "NIKON CORPORATION".into(),
        model: "NIKON D750".into(),
        width: 6000,
        height: 4000,
        wb: [2., 1., 1.5],
        cam_xyz: [
            [0.7866, -0.2108, -0.0555],
            [-0.4869, 1.2483, 0.2681],
            [-0.1176, 0.2069, 0.7501],
        ],
        ..Default::default()
    };
    let profiles: Vec<_> = crate::camera_profiles::open::standard(&m)
        .into_iter()
        .map(std::sync::Arc::new)
        .collect();
    let defaults = crate::raw_defaults::DevelopDefaults::default();
    let resolved =
        crate::edits::resolve(&cat.edit_record(photo.id)?, &nef, &m, &profiles, &defaults)?;
    assert_eq!(resolved.origin, crate::edits::Origin::Lightroom);
    assert_eq!(resolved.recipe.temperature, 4034.);
    assert_eq!(resolved.recipe.tint, 20.);
    assert_eq!(resolved.recipe.exposure, 0.75);
    assert_eq!(resolved.recipe.masks.len(), 1);

    // Save a RAWmakase edit and create a virtual copy, then update the sidecar
    // and run Read Metadata from Files: master gets the new sidecar edit, copy
    // keeps its own, and restore_metadata_with_edits puts the RAWmakase edit back.
    let mut own = crate::model::recipe::Recipe::with_profiles(&m, &profiles);
    own.exposure = -0.5;
    let ident = crate::storage::Identity::read(&nef)?;
    cat.save_edit(
        photo.id,
        &nef,
        &ident,
        &own,
        &Default::default(),
        super::super::HistoryUpdate::Keep,
    )?;
    let copy = cat.create_virtual_copy(photo.id)?;
    let meta_before = cat.metadata_snapshot(&[photo.id])?;
    let edits_before = cat.edit_row_snapshots(&[photo.id])?;

    std::fs::write(&xmp_path, lrt_sidecar(5, "+1.25", "5100", "-10"))?;
    let report = cat.read_metadata_from_files(&[photo.id, copy])?;
    assert_eq!(report, SidecarReport::default());
    assert!(cat.load_edit(photo.id, &nef)?.is_none());
    let resolved_after =
        crate::edits::resolve(&cat.edit_record(photo.id)?, &nef, &m, &profiles, &defaults)?;
    assert_eq!(resolved_after.origin, crate::edits::Origin::Lightroom);
    assert_eq!(resolved_after.recipe.exposure, 1.25);
    assert_eq!(resolved_after.recipe.temperature, 5100.);
    assert_eq!(resolved_after.recipe.tint, -10.);
    // Virtual copy kept its own saved edit.
    assert_eq!(cat.load_edit(copy, &nef)?.unwrap().recipe.exposure, -0.5);

    // Undo via restore_metadata_with_edits restores the saved RAWmakase edit.
    let meta_after = cat.metadata_snapshot(&[photo.id])?;
    cat.restore_metadata_with_edits(&meta_before, &meta_after, &[], &[], &edits_before, &[])?;
    assert_eq!(
        cat.load_edit(photo.id, &nef)?.unwrap().recipe.exposure,
        -0.5
    );
    Ok(())
}

/// Read Metadata from Files replaces every row of an edit made in RAWmakase
/// (its recipe, its masks in `local_edits` and its History), also when the
/// sidecar has not changed since it was first read, and Undo and Redo put
/// each row back as it was, the sidecar's settings included.
#[test]
fn read_metadata_from_files_replaces_and_restores_every_edit_row() -> Result<()> {
    use crate::catalog::{HistoryUpdate, SavedHistory, SavedStep, StoredHistory};
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("sequence");
    std::fs::create_dir(&folder)?;
    let nef = folder.join("DSC_0001.NEF");
    std::fs::write(&nef, b"synthetic nef")?;
    std::fs::write(
        folder.join("DSC_0001.xmp"),
        lrt_sidecar(4, "+0.75", "4034", "+20"),
    )?;
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let id = id_of(&cat, "DSC_0001.NEF")?;
    let read = cat.edit_row_snapshots(&[id])?;
    assert!(read[0].lightroom_develop.is_some());

    // An edit made in RAWmakase on top: the sidecar's mask, another exposure
    // and a History step.
    let m = crate::camera_data::Metadata {
        make: "NIKON CORPORATION".into(),
        model: "NIKON D750".into(),
        width: 6000,
        height: 4000,
        wb: [2., 1., 1.5],
        ..Default::default()
    };
    let defaults = crate::raw_defaults::DevelopDefaults::default();
    let mut own = crate::edits::resolve(&cat.edit_record(id)?, &nef, &m, &[], &defaults)?.recipe;
    assert_eq!(own.masks.len(), 1);
    own.exposure = -0.5;
    let history = SavedHistory {
        origin: crate::model::recipe::Recipe::default(),
        steps: vec![SavedStep {
            name: "Exposure".into(),
            value: "-0.50".into(),
            recipe: own.clone(),
        }],
        applied: 1,
    };
    cat.save_edit(
        id,
        &nef,
        &crate::storage::Identity::read(&nef)?,
        &own,
        &Default::default(),
        HistoryUpdate::Replace(&history),
    )?;
    let before = cat.edit_row_snapshots(&[id])?;
    assert!(before[0].recipe.is_some());
    assert!(before[0].local_edits.is_some());
    assert!(before[0].develop_history.is_some());
    let meta = cat.metadata_snapshot(&[id])?;

    // The sidecar is as it was when the folder was added.
    cat.read_metadata_from_files(&[id])?;
    let after = cat.edit_row_snapshots(&[id])?;
    assert_eq!(after, read);
    assert!(cat.load_edit(id, &nef)?.is_none());
    assert!(matches!(cat.load_history(id), StoredHistory::None));
    let resolved = crate::edits::resolve(&cat.edit_record(id)?, &nef, &m, &[], &defaults)?;
    assert_eq!(resolved.origin, crate::edits::Origin::Lightroom);
    assert_eq!(resolved.recipe.exposure, 0.75);
    assert_eq!(resolved.recipe.masks.len(), 1);

    // Undo, then Redo.
    cat.restore_metadata_with_edits(&meta, &meta, &[], &[], &before, &[])?;
    assert_eq!(cat.edit_row_snapshots(&[id])?, before);
    assert_eq!(cat.load_edit(id, &nef)?.unwrap().recipe.exposure, -0.5);
    assert_eq!(cat.load_history(id).readable().unwrap(), Some(history));
    cat.restore_metadata_with_edits(&meta, &meta, &[], &[], &after, &[])?;
    assert_eq!(cat.edit_row_snapshots(&[id])?, read);

    // The sidecar changes: another packet is read, and Undo and Redo put
    // each packet back, not only the rows beside it.
    std::fs::write(
        folder.join("DSC_0001.xmp"),
        lrt_sidecar(4, "+1.25", "4034", "+20"),
    )?;
    cat.read_metadata_from_files(&[id])?;
    let changed = cat.edit_row_snapshots(&[id])?;
    assert!(changed[0].lightroom_develop.is_some());
    assert_ne!(changed[0].lightroom_develop, read[0].lightroom_develop);
    cat.restore_metadata_with_edits(&meta, &meta, &[], &[], &read, &[])?;
    assert_eq!(cat.edit_row_snapshots(&[id])?, read);
    cat.restore_metadata_with_edits(&meta, &meta, &[], &[], &changed, &[])?;
    assert_eq!(cat.edit_row_snapshots(&[id])?, changed);
    Ok(())
}

/// Descriptive-only sidecars, `crs:HasSettings="False"`, and Lightroom-exported
/// JPEGs with `crs:AlreadyApplied="True"` never overwrite or synthesize develop edits.
#[test]
fn sidecars_without_unapplied_develop_keep_existing_edits_and_skip_exported_jpegs() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    let nef = folder.join("A.NEF");
    std::fs::write(&nef, b"synthetic nef")?;
    let exported_jpg = folder.join("Exported.JPG");
    let baked = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                xmp:Rating="3" crs:HasSettings="True" crs:AlreadyApplied="True"
                crs:Exposure2012="+2.0"/>
        </rdf:RDF>
    </x:xmpmeta>"#;
    std::fs::write(&exported_jpg, jpeg_with(baked)?)?;

    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let nef_id = id_of(&cat, "A.NEF")?;
    let jpg_id = id_of(&cat, "Exported.JPG")?;
    // Exported JPEG's rating was read, but its AlreadyApplied="True" crs:* was not.
    let jpg_photo = cat.photos()?.into_iter().find(|p| p.id == jpg_id).unwrap();
    assert_eq!(jpg_photo.rating, 3);
    assert!(!jpg_photo.has_lightroom_edits);
    assert!(!cat.has_edit(jpg_id)?);

    // Save an edit on A.NEF, then Read Metadata from Files with a descriptive-only
    // sidecar and with HasSettings="False": the saved RAWmakase edit survives both.
    let own = crate::model::recipe::Recipe {
        exposure: 0.6,
        ..Default::default()
    };
    let ident = crate::storage::Identity::read(&nef)?;
    cat.save_edit(
        nef_id,
        &nef,
        &ident,
        &own,
        &Default::default(),
        super::super::HistoryUpdate::Keep,
    )?;
    std::fs::write(
        folder.join("A.NEF.xmp"),
        xmp(r#"dc:title="Descriptive""#, ""),
    )?;
    cat.read_metadata_from_files(&[nef_id])?;
    assert_eq!(title(&cat, nef_id)?, set("Descriptive"));
    assert_eq!(cat.load_edit(nef_id, &nef)?.unwrap().recipe.exposure, 0.6);

    std::fs::write(
        folder.join("A.NEF.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"
                    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    dc:title="Reset" crs:HasSettings="False"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    cat.read_metadata_from_files(&[nef_id])?;
    assert_eq!(title(&cat, nef_id)?, set("Reset"));
    assert_eq!(cat.load_edit(nef_id, &nef)?.unwrap().recipe.exposure, 0.6);
    Ok(())
}

/// A malformed `crs:*` block is reported as unreadable while readable
/// descriptive metadata from the same sidecar is still imported.
#[test]
fn malformed_sidecar_develop_reports_unreadable_while_keeping_descriptive() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let nef = dir.path().join("Broken.NEF");
    std::fs::write(&nef, b"synthetic nef")?;
    std::fs::write(
        dir.path().join("Broken.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    xmp:Rating="4" crs:HasSettings="True">
                    <crs:ToneCurvePV2012><rdf:Seq><rdf:li>not,a,point</rdf:li></rdf:Seq></crs:ToneCurvePV2012>
                </rdf:Description>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    let (read, report) = read_file(&nef, |_| None);
    assert_eq!(report.unreadable.len(), 1);
    let read = read.expect("descriptive metadata still read");
    assert_eq!(read.descriptive.rating, Some(4));
    assert_eq!(read.develop, None);
    Ok(())
}

/// A sidecar that explicitly suppresses develop (`HasSettings="False"` or
/// `AlreadyApplied="True"`) or has a malformed `crs:*` block must not fall back
/// to stale embedded `crs:*` settings inside the photo file; a descriptive-only
/// sidecar still inherits embedded `crs:*`.
#[test]
fn sidecar_suppressed_or_malformed_develop_does_not_fall_back_to_embedded_xmp() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let jpg = dir.path().join("Photo.JPG");
    let embedded = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
        <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                xmp:Rating="2" crs:HasSettings="True" crs:Exposure2012="+1.5"/>
        </rdf:RDF>
    </x:xmpmeta>"#;
    std::fs::write(&jpg, jpeg_with(embedded)?)?;
    let sidecar = dir.path().join("Photo.JPG.xmp");

    // 1. HasSettings="False" suppresses embedded develop settings.
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:HasSettings="False"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    let (read, report) = read_file(&jpg, |_| None);
    assert_eq!(report, SidecarReport::default());
    let read = read.unwrap();
    assert_eq!(read.descriptive.rating, Some(2));
    assert_eq!(read.develop, None);

    // 2. AlreadyApplied="True" suppresses embedded develop settings.
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:AlreadyApplied="True" crs:Exposure2012="+2.0"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    let (read, report) = read_file(&jpg, |_| None);
    assert_eq!(report, SidecarReport::default());
    assert_eq!(read.unwrap().develop, None);

    // 3. Malformed crs:* reports unreadable and suppresses embedded develop.
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:HasSettings="True">
                    <crs:ToneCurvePV2012><rdf:Seq><rdf:li>bad</rdf:li></rdf:Seq></crs:ToneCurvePV2012>
                </rdf:Description>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    let (read, report) = read_file(&jpg, |_| None);
    assert_eq!(report.unreadable.len(), 1);
    assert_eq!(read.unwrap().develop, None);

    // 4. Invalid boolean flag (`HasCrop="garbage"`) reports unreadable and
    // suppresses fallback to stale embedded develop settings.
    std::fs::write(
        &sidecar,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:HasCrop="garbage"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    let (read, report) = read_file(&jpg, |_| None);
    assert_eq!(report.unreadable.len(), 1);
    assert_eq!(read.unwrap().develop, None);

    // 5. Broken/unreadable sidecar XML reports unreadable and suppresses
    // embedded develop settings while preserving embedded descriptive metadata.
    std::fs::write(&sidecar, b"<x:xmpmeta><rdf:RDF>")?;
    let (read, report) = read_file(&jpg, |_| None);
    assert_eq!(report.unreadable.len(), 1);
    let read = read.unwrap();
    assert_eq!(read.descriptive.rating, Some(2));
    assert_eq!(read.develop, None);

    // 5. Descriptive-only sidecar (no crs:*) still inherits embedded develop.
    std::fs::write(&sidecar, xmp(r#"dc:title="From sidecar""#, ""))?;
    let (read, report) = read_file(&jpg, |_| None);
    assert_eq!(report, SidecarReport::default());
    let read = read.unwrap();
    assert_eq!(read.descriptive.title, set("From sidecar"));
    assert!(
        read.develop
            .as_deref()
            .is_some_and(|x| x.contains(r#"crs:Exposure2012="+1.5""#))
    );
    Ok(())
}

/// `Merge::FillEmpty` must not store `lightroom_develop` underneath an
/// existing saved RAWmakase `recipe` (for example on HDR/Panorama DNGs that
/// already have a starting recipe).
#[test]
fn fill_empty_does_not_write_sidecar_develop_underneath_existing_recipe() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("photos");
    std::fs::create_dir(&folder)?;
    let nef = folder.join("Merged.DNG");
    std::fs::write(&nef, b"synthetic dng")?;

    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let id = id_of(&cat, "Merged.DNG")?;
    let own = crate::model::recipe::Recipe {
        exposure: 0.4,
        ..Default::default()
    };
    let ident = crate::storage::Identity::read(&nef)?;
    cat.save_edit(
        id,
        &nef,
        &ident,
        &own,
        &Default::default(),
        super::super::HistoryUpdate::Keep,
    )?;

    let meta = FileMetadata {
        descriptive: crate::xmp::descriptive::Read {
            title: set("Merged HDR"),
            ..Default::default()
        },
        develop: Some(lrt_sidecar(4, "+1.50", "5000", "0")),
        sidecar_only: false,
    };
    let report = cat.apply_file_metadata(
        &[(id, folder.join("Merged.DNG"), meta)],
        &[],
        crate::catalog::Merge::FillEmpty,
        None,
    )?;
    assert_eq!(report, SidecarReport::default());
    assert_eq!(title(&cat, id)?, set("Merged HDR"));
    let photo = cat.photos()?.into_iter().find(|p| p.id == id).unwrap();
    assert!(!photo.has_lightroom_edits);
    let record = cat.edit_record(id)?;
    assert!(record.lightroom().is_none());
    assert_eq!(record.saved(&nef)?.unwrap().recipe.exposure, 0.4);
    Ok(())
}

/// Read Metadata from Files can write each photo's settings as converted, with
/// its History, in the read's own transaction: the file's settings, the edit
/// and the History all land. An edit that can't be saved is refused as it is
/// prepared, before the write.
#[test]
fn read_metadata_writes_converted_edits_with_the_read() -> Result<()> {
    use crate::catalog::{EditToSave, HistoryUpdate, SavedHistory, SavedStep};
    use crate::model::recipe::Recipe;
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("sequence");
    std::fs::create_dir(&folder)?;
    let mut nefs = Vec::new();
    for n in 1..=2 {
        let nef = folder.join(format!("DSC_000{n}.NEF"));
        std::fs::write(&nef, format!("synthetic nef {n}"))?;
        std::fs::write(
            folder.join(format!("DSC_000{n}.xmp")),
            lrt_sidecar(1, "+0.25", "4034", "+20"),
        )?;
        nefs.push(nef);
    }
    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    cat.add_folder(&folder)?;
    let ids = [id_of(&cat, "DSC_0001.NEF")?, id_of(&cat, "DSC_0002.NEF")?];
    let own = Recipe {
        exposure: -0.5,
        ..Recipe::default()
    };
    let history = SavedHistory {
        origin: Recipe::default(),
        steps: vec![SavedStep {
            name: "Exposure".into(),
            value: "-0.50".into(),
            recipe: own.clone(),
        }],
        applied: 1,
    };
    for (id, nef) in ids.iter().zip(&nefs) {
        cat.save_edit(
            *id,
            nef,
            &crate::storage::Identity::read(nef)?,
            &own,
            &Default::default(),
            HistoryUpdate::Replace(&history),
        )?;
    }
    let before = cat.edit_row_snapshots(&ids)?;
    for nef in &nefs {
        std::fs::write(
            nef.with_extension("xmp"),
            lrt_sidecar(5, "+0.75", "4034", "+20"),
        )?;
    }
    let reads: Vec<_> = ids
        .iter()
        .zip(&nefs)
        .map(|(id, nef)| (*id, nef.clone(), reread_file(nef, |_| None).0.unwrap()))
        .collect();
    let read = Recipe {
        exposure: 0.75,
        ..Recipe::default()
    };
    let mut with_step = history.clone();
    with_step.steps.push(SavedStep {
        name: "From Metadata".into(),
        value: String::new(),
        recipe: read.clone(),
    });
    with_step.applied = 2;
    let export = Default::default();
    let first = crate::storage::Identity::read(&nefs[0])?;
    // The second photo's edit names the first photo's file: it can't be saved.
    let edits = [
        EditToSave {
            id: ids[0],
            original: (&nefs[0]).into(),
            source: &first,
            recipe: &read,
            export: &export,
            history: HistoryUpdate::Replace(&with_step),
        },
        EditToSave {
            id: ids[1],
            original: (&nefs[1]).into(),
            source: &first,
            recipe: &read,
            export: &export,
            history: HistoryUpdate::Replace(&with_step),
        },
    ];
    // It is refused as it is prepared, before the write: the read leaves
    // that photo out.
    assert!(crate::catalog::PreparedEdit::new(&edits[1]).is_err());
    let report = cat
        .apply_file_metadata_with_edits(
            &reads[..1],
            &[],
            Merge::Overwrite,
            None,
            vec![crate::catalog::PreparedEdit::new(&edits[0])?],
            &Default::default(),
        )?
        .report;

    assert_eq!(cat.load_edit(ids[0], &nefs[0])?.unwrap().recipe, read);
    assert_eq!(cat.load_history(ids[0]).readable()?, Some(with_step));
    let after = cat.edit_row_snapshots(&ids)?;
    assert_ne!(after[0].lightroom_develop, before[0].lightroom_develop);
    let rating = |id: PhotoId| -> Result<i32> {
        Ok(cat
            .photos()?
            .into_iter()
            .find(|p| p.id == id)
            .unwrap()
            .rating)
    };
    assert_eq!(rating(ids[0])?, 5);
    // The second photo is as it was, its rating too.
    assert_eq!(after[1], before[1]);
    assert_eq!(rating(ids[1])?, 1);
    assert!(report.unreadable.is_empty());
    Ok(())
}

/// Wraps an embedded `jpeg` in a minimal Fujifilm RAF header (pointers at
/// bytes 84..92, matching cameras' 148-byte header).
fn raf_from_jpeg(jpeg: &[u8]) -> Vec<u8> {
    let mut out = b"FUJIFILMCCD-RAW 0201FF000000X-T5".to_vec();
    out.resize(148, 0);
    out[84..88].copy_from_slice(&148u32.to_be_bytes());
    out[88..92].copy_from_slice(&(jpeg.len() as u32).to_be_bytes());
    out.extend_from_slice(jpeg);
    out
}

/// Builds a JPEG segment (`0xFF`, `marker`, big-endian length including the two
/// length bytes, then `payload`).
fn jpeg_segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend([0xff, marker]);
    out.extend(((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Builds a big-endian EXIF TIFF (as Fujifilm RAF previews write it) whose
/// ExifIFD holds a little-endian `"FUJIFILM"` MakerNote with optional tag
/// `0x1431` (`Rating`).
fn fuji_exif_tiff(makernote_rating: Option<u32>) -> Vec<u8> {
    let mut mn = b"FUJIFILM".to_vec();
    mn.extend(12u32.to_le_bytes());
    if let Some(rating) = makernote_rating {
        mn.extend(1u16.to_le_bytes());
        mn.extend(0x1431u16.to_le_bytes());
        mn.extend(4u16.to_le_bytes()); // LONG
        mn.extend(1u32.to_le_bytes());
        mn.extend(rating.to_le_bytes());
    } else {
        mn.extend(1u16.to_le_bytes());
        mn.extend(0x1401u16.to_le_bytes()); // FilmMode, no Rating tag
        mn.extend(3u16.to_le_bytes()); // SHORT
        mn.extend(1u32.to_le_bytes());
        mn.extend([0, 0, 0, 0]);
    }
    mn.extend(0u32.to_le_bytes());

    // Big-endian TIFF: header (8) + IFD0 (2+12+4 = 18) + ExifIFD (2+12+4 = 18)
    // + MakerNote bytes at offset 44.
    let mut tiff = b"MM\0*".to_vec();
    tiff.extend(8u32.to_be_bytes());
    // IFD0: 1 entry (0x8769 ExifIFD -> offset 26)
    tiff.extend(1u16.to_be_bytes());
    tiff.extend(0x8769u16.to_be_bytes());
    tiff.extend(4u16.to_be_bytes());
    tiff.extend(1u32.to_be_bytes());
    tiff.extend(26u32.to_be_bytes());
    tiff.extend(0u32.to_be_bytes());
    // ExifIFD at offset 26: 1 entry (0x927C MakerNote -> offset 44)
    tiff.extend(1u16.to_be_bytes());
    tiff.extend(0x927cu16.to_be_bytes());
    tiff.extend(7u16.to_be_bytes()); // UNDEFINED
    tiff.extend((mn.len() as u32).to_be_bytes());
    tiff.extend(44u32.to_be_bytes());
    tiff.extend(0u32.to_be_bytes());
    assert_eq!(tiff.len(), 44);
    tiff.extend_from_slice(&mn);
    tiff
}

/// A synthetic Fujifilm RAF carrying an optional APP1 Exif (with optional
/// MakerNote `0x1431` rating) and optional APP1 XMP (with optional trailing
/// NULs as X-T5 / X-T4 / X100V write, or 0 trailing NULs as GFX100RF / X100VI
/// write).
fn raf_fixture(
    makernote_rating: Option<u32>,
    xmp_packet: Option<&[u8]>,
    trailing_nuls: usize,
    dummy_app1: bool,
) -> Vec<u8> {
    let mut jpeg = vec![0xff, 0xd8];
    let mut exif_payload = b"Exif\0\0".to_vec();
    exif_payload.extend(fuji_exif_tiff(makernote_rating));
    jpeg.extend(jpeg_segment(0xe1, &exif_payload));
    if dummy_app1 {
        jpeg.extend(jpeg_segment(0xe1, &[0u8; 10]));
    }
    if let Some(packet) = xmp_packet {
        let mut xmp_payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        xmp_payload.extend_from_slice(packet);
        xmp_payload.extend(std::iter::repeat_n(0u8, trailing_nuls));
        jpeg.extend(jpeg_segment(0xe1, &xmp_payload));
    }
    jpeg.extend([0xff, 0xda, 0x00, 0x02, 0xff, 0xd9]);
    raf_from_jpeg(&jpeg)
}

fn fuji_xmp_element_rating(rating: i32) -> Vec<u8> {
    format!(
        "<?xpacket begin='\u{feff}' id='W5M0MpCehiHzreSzNTczkc9d'?>\r\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\">\
         <xmp:Rating>{rating}</xmp:Rating>\
         </rdf:Description></rdf:RDF></x:xmpmeta>\r\n\
         <?xpacket end='w'?>"
    )
    .into_bytes()
}

/// Universal Fujifilm RAF in-camera ratings (#1718): newer bodies' embedded
/// APP1 XMP (both with and without trailing NULs) and older bodies' MakerNote
/// tag 0x1431 are imported, merge below sidecars field by field, and apply on
/// Read Metadata from Files as Lightroom Classic 16.0.1 does.
#[test]
fn fujifilm_raf_embedded_xmp_and_makernote_ratings_import_and_reread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("fuji");
    std::fs::create_dir(&folder)?;
    let w = |name: &str, bytes: &[u8]| std::fs::write(folder.join(name), bytes);

    // Newer RAFs: Variant 1 (2 trailing NULs, e.g. X-T5) and Variant 2 (0 trailing NULs, e.g. GFX100RF).
    w(
        "xt5_v1.RAF",
        &raf_fixture(None, Some(&fuji_xmp_element_rating(3)), 2, false),
    )?;
    w(
        "gfx100rf_v2.RAF",
        &raf_fixture(None, Some(&fuji_xmp_element_rating(4)), 0, false),
    )?;
    w(
        "xt5_unrated.RAF",
        &raf_fixture(None, Some(&fuji_xmp_element_rating(0)), 2, false),
    )?;
    // Older RAFs: MakerNote 0x1431 (with X-Pro2/X-T2's dummy 10-NUL APP1 segment).
    w("xt3_mn.RAF", &raf_fixture(Some(3), None, 0, true))?;
    w("x100f_mn_zero.RAF", &raf_fixture(Some(0), None, 0, false))?;
    // Very old FinePix RAF: neither APP1 XMP nor MakerNote 0x1431.
    w("finepix_old.RAF", &raf_fixture(None, None, 0, false))?;
    // Sidecar precedence on both XMP RAF and MakerNote RAF.
    w(
        "sidecar_override.RAF",
        &raf_fixture(None, Some(&fuji_xmp_element_rating(3)), 2, false),
    )?;
    w(
        "sidecar_override.xmp",
        xmp(r#"xmp:Rating="1""#, "").as_bytes(),
    )?;
    w("sidecar_zero.RAF", &raf_fixture(Some(4), None, 0, false))?;
    w("sidecar_zero.xmp", xmp(r#"xmp:Rating="0""#, "").as_bytes())?;
    w(
        "sidecar_title_only_xmp.RAF",
        &raf_fixture(None, Some(&fuji_xmp_element_rating(3)), 0, false),
    )?;
    w(
        "sidecar_title_only_xmp.xmp",
        xmp(r#"dc:title="Sidecar Title""#, "").as_bytes(),
    )?;
    w(
        "sidecar_title_only_mn.RAF",
        &raf_fixture(Some(4), None, 0, false),
    )?;
    w(
        "sidecar_title_only_mn.xmp",
        xmp(r#"dc:title="Older Title""#, "").as_bytes(),
    )?;
    // RAF with corrupt non-UTF-8 XMP packet: reported unreadable.
    w(
        "bad_xmp.RAF",
        &raf_fixture(None, Some(&[0xff, 0xfe, 0xfd]), 0, false),
    )?;

    let mut cat = Catalog::create(&dir.path().join("Photos.rawmakase"))?;
    let (added, report) = cat.add_folder_with(&folder, &Default::default())?;
    assert_eq!(added, 11);
    assert_eq!(
        report.unreadable.iter().map(|(p, _)| p).collect::<Vec<_>>(),
        [&folder.join("bad_xmp.RAF").canonicalize()?]
    );

    let rating = |cat: &Catalog, name: &str| -> Result<i32> {
        let id = id_of(cat, name)?;
        Ok(cat
            .photos()?
            .into_iter()
            .find(|p| p.id == id)
            .unwrap()
            .rating)
    };
    assert_eq!(rating(&cat, "xt5_v1.RAF")?, 3);
    assert_eq!(rating(&cat, "gfx100rf_v2.RAF")?, 4);
    assert_eq!(rating(&cat, "xt5_unrated.RAF")?, 0);
    assert_eq!(rating(&cat, "xt3_mn.RAF")?, 3);
    assert_eq!(rating(&cat, "x100f_mn_zero.RAF")?, 0);
    assert_eq!(rating(&cat, "finepix_old.RAF")?, 0);
    assert_eq!(rating(&cat, "sidecar_override.RAF")?, 1);
    assert_eq!(rating(&cat, "sidecar_zero.RAF")?, 0);
    assert_eq!(rating(&cat, "sidecar_title_only_xmp.RAF")?, 3);
    assert_eq!(
        title(&cat, id_of(&cat, "sidecar_title_only_xmp.RAF")?)?,
        set("Sidecar Title")
    );
    assert_eq!(rating(&cat, "sidecar_title_only_mn.RAF")?, 4);
    assert_eq!(
        title(&cat, id_of(&cat, "sidecar_title_only_mn.RAF")?)?,
        set("Older Title")
    );

    // Rate everything 5 stars in the catalog and run Read Metadata from Files:
    // files carrying Rating 0..5 overwrite to their file/sidecar rating; a file
    // with neither XMP nor 0x1431 keeps its catalog rating.
    let reread_names = [
        "xt5_v1.RAF",
        "gfx100rf_v2.RAF",
        "xt5_unrated.RAF",
        "xt3_mn.RAF",
        "x100f_mn_zero.RAF",
        "finepix_old.RAF",
        "sidecar_override.RAF",
        "sidecar_zero.RAF",
        "sidecar_title_only_xmp.RAF",
        "sidecar_title_only_mn.RAF",
    ];
    let ids: Vec<PhotoId> = reread_names
        .iter()
        .map(|name| id_of(&cat, name))
        .collect::<Result<_>>()?;
    for &id in &ids {
        cat.set_metadata(id, 5, 0, "")?;
    }
    let report = cat.read_metadata_from_files(&ids)?;
    assert_eq!(report, SidecarReport::default());
    assert_eq!(rating(&cat, "xt5_v1.RAF")?, 3);
    assert_eq!(rating(&cat, "gfx100rf_v2.RAF")?, 4);
    assert_eq!(rating(&cat, "xt5_unrated.RAF")?, 0);
    assert_eq!(rating(&cat, "xt3_mn.RAF")?, 3);
    assert_eq!(rating(&cat, "x100f_mn_zero.RAF")?, 0);
    assert_eq!(rating(&cat, "finepix_old.RAF")?, 5);
    assert_eq!(rating(&cat, "sidecar_override.RAF")?, 1);
    assert_eq!(rating(&cat, "sidecar_zero.RAF")?, 0);
    assert_eq!(rating(&cat, "sidecar_title_only_xmp.RAF")?, 3);
    assert_eq!(rating(&cat, "sidecar_title_only_mn.RAF")?, 4);

    // Offline RAF: Read Metadata from Files leaves existing rating untouched
    // and reports no error.
    let xt5_id = id_of(&cat, "xt5_v1.RAF")?;
    cat.set_metadata(xt5_id, 5, 0, "")?;
    std::fs::remove_file(folder.join("xt5_v1.RAF"))?;
    let report = cat.read_metadata_from_files(&[xt5_id])?;
    assert_eq!(report, SidecarReport::default());
    assert_eq!(rating(&cat, "xt5_v1.RAF")?, 5);

    // Non-NotFound I/O error on a .RAF (e.g. a directory at that path, yielding
    // EISDIR/PermissionDenied rather than NotFound) is reported in `unreadable`
    // and `reread_file` returns `None` instead of treating it as empty XMP.
    let unreadable_raf = folder.join("unreadable.RAF");
    std::fs::create_dir(&unreadable_raf)?;
    let (reread, report) = reread_file(&unreadable_raf, |_| None);
    assert_eq!(reread, None);
    assert_eq!(
        report.unreadable.iter().map(|(p, _)| p).collect::<Vec<_>>(),
        [&unreadable_raf]
    );
    Ok(())
}

/// When a RAF carries both an APP1 XMP packet and MakerNote 0x1431: an XMP
/// rating wins over MakerNote, while an XMP packet without a rating falls back
/// to MakerNote; embedded XMP Creator keeps Preferences defaults out, while a
/// rating-only RAF still receives Preferences defaults.
#[test]
fn fujifilm_raf_xmp_and_makernote_interaction_and_defaults() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("fuji");
    std::fs::create_dir(&folder)?;
    let w = |name: &str, bytes: &[u8]| std::fs::write(folder.join(name), bytes);

    w(
        "both_xmp_wins.RAF",
        &raf_fixture(Some(4), Some(&fuji_xmp_element_rating(2)), 0, false),
    )?;
    let title_only = xmp(r#"dc:title="In-RAF Title""#, "").into_bytes();
    w(
        "both_mn_fallback.RAF",
        &raf_fixture(Some(4), Some(&title_only), 0, false),
    )?;
    let with_creator = xmp(
        r#"xmp:Rating="3""#,
        "<dc:creator><rdf:Seq><rdf:li>Camera Owner</rdf:li></rdf:Seq></dc:creator>",
    )
    .into_bytes();
    w(
        "with_creator.RAF",
        &raf_fixture(None, Some(&with_creator), 0, false),
    )?;
    w("mn_only.RAF", &raf_fixture(Some(2), None, 0, false))?;

    let mut cat = Catalog::create_reading(
        &dir.path().join("Photos.rawmakase"),
        crate::catalog::FileReaders {
            camera_exif: |_| None,
            raw_xmp: |_| None,
        },
    )?;
    let defaults = crate::catalog::NewPhotoDefaults::new(crate::catalog::MetadataDefaults {
        creator: "Default Creator".into(),
        copyright: "© Default".into(),
    });
    let (_, report) = cat.add_folder_with(&folder, &defaults)?;
    assert_eq!(report, SidecarReport::default());

    let rating = |name: &str| -> Result<i32> {
        let id = id_of(&cat, name)?;
        Ok(cat
            .photos()?
            .into_iter()
            .find(|p| p.id == id)
            .unwrap()
            .rating)
    };
    assert_eq!(rating("both_xmp_wins.RAF")?, 2);
    assert_eq!(rating("both_mn_fallback.RAF")?, 4);
    assert_eq!(
        title(&cat, id_of(&cat, "both_mn_fallback.RAF")?)?,
        set("In-RAF Title")
    );
    assert_eq!(rating("with_creator.RAF")?, 3);
    assert_eq!(
        cat.descriptive(id_of(&cat, "with_creator.RAF")?)?.creator,
        Some(Value::Set(vec!["Camera Owner".into()]))
    );
    assert_eq!(
        cat.descriptive(id_of(&cat, "with_creator.RAF")?)?.copyright,
        set("© Default")
    );
    assert_eq!(rating("mn_only.RAF")?, 2);
    assert_eq!(
        cat.descriptive(id_of(&cat, "mn_only.RAF")?)?.creator,
        Some(Value::Set(vec!["Default Creator".into()]))
    );
    Ok(())
}
