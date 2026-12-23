//! The community profiles' Color, Standard and Flat in the library listing, over a
//! synthetic catalogue of original profiles.
use super::*;
use crate::camera_profiles::catalogue::{Found, generate, parse_sources};
use crate::camera_profiles::community::{self, COLOR, FLAT, STANDARD};

const SOURCES: &str = include_str!("../../../../data/camera-profiles/sources.toml");
const CAMERA: &str = "NIKON Z F";

/// An original synthetic DCP for [`CAMERA`]: a forward matrix that isn't the
/// identity, a public-domain notice and, when given, a tone curve.
fn dcp(name: &str, matrix: [f32; 9], tone: Option<&[f32]>) -> Vec<u8> {
    let text = |s: &str| format!("{s}\0").into_bytes();
    let rational: Vec<u8> = matrix
        .iter()
        .flat_map(|v| [(v * 10_000.).round() as i32, 10_000])
        .flat_map(i32::to_le_bytes)
        .collect();
    let mut entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (50708, 2, CAMERA.len() as u32 + 1, text(CAMERA)),
        (50936, 2, name.len() as u32 + 1, text(name)),
    ];
    if let Some(tone) = tone {
        let floats = tone.iter().flat_map(|v| v.to_le_bytes()).collect();
        entries.push((50940, 11, tone.len() as u32, floats));
    }
    entries.push((50942, 2, 14, text("public domain")));
    entries.push((50964, 10, 9, rational));
    let mut at = 8 + 2 + entries.len() * 12 + 4;
    let mut bytes = b"IIRC".to_vec();
    bytes.extend(8u32.to_le_bytes());
    bytes.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, count, data) in &entries {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(count.to_le_bytes());
        bytes.extend((at as u32).to_le_bytes());
        at += data.len();
    }
    bytes.extend(0u32.to_le_bytes());
    for (.., data) in entries {
        bytes.extend(data);
    }
    bytes
}

const FORWARD: [f32; 9] = [
    0.6656, 0.1232, 0.1755, 0.3004, 0.6474, 0.0522, 0.0001, 0.0022, 0.8228,
];
const LINEAR: &[f32] = &[0., 0., 1., 1.];

/// A catalogue holding `files` (RawTherapee's, by file name), kept for the test run.
fn catalogue_of(files: &[(&str, &[u8])]) -> &'static Catalogue {
    let files: Vec<_> = files
        .iter()
        .map(|(file, bytes)| ("rawtherapee", *file, *bytes))
        .collect();
    Catalogue::for_test(&files)
}

fn zf() -> Metadata {
    Metadata {
        make: "NIKON".into(),
        model: "Z f".into(),
        ..Default::default()
    }
}

fn cameras(catalogue: &'static Catalogue) -> Cameras {
    Cameras {
        catalogue,
        ..Cameras::default()
    }
}

fn find<'a>(listed: &'a Listed, name: &str) -> &'a Arc<CameraProfile> {
    listed
        .profiles
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("{name} is not listed"))
}

/// The file the catalogue pins, with a flat curve, lists as Flat beside Standard
/// with the DNG default curve and Color with the community Color look, all three in
/// a submenu named after the profile and its source; the library's cached scan and
/// an in-memory snapshot list the same.
#[test]
fn a_community_profile_lists_as_flat_standard_and_color() -> Result<()> {
    let bytes = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &bytes)]);
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("NIKON Z F.dcp"), &bytes)?;
    let dirs = [dir.path().to_path_buf()];
    let scanned = listed_in(&dirs, &zf(), &cameras(catalogue));
    let snapshot = ProfileSnapshot::from_dirs_in(&dirs, catalogue).listed(&zf());
    for listed in [&scanned, &snapshot] {
        let file = find(listed, CAMERA);
        let standard = find(listed, "NIKON Z F Standard");
        let color = find(listed, "NIKON Z F Color");
        for (p, title, rank) in [(color, COLOR, 0), (standard, STANDARD, 1), (file, FLAT, 2)] {
            assert_eq!(
                listed.groups.entry(p),
                MenuEntry {
                    group: Some("NIKON Z F (RawTherapee)".into()),
                    section: None,
                    title: format!("NIKON Z F {title} (RawTherapee)"),
                    short: Some(title.into()),
                    rank,
                }
            );
        }
        assert_eq!(file.tone, [[0., 0.], [1., 1.]]);
        assert!(file.enhanced.is_none());
        // Standard is the file with the default curve, nothing else changed: a
        // camera profile, not a look, whose table would clip before Vibrance.
        let mut expected = (**file).clone();
        expected.name = "NIKON Z F Standard".into();
        expected.tone = crate::camera_profiles::default_tone();
        assert_eq!(**standard, expected);
        // Color is a look over Standard with Profile Amount and a stable UUID
        // derived from the pinned digest alone.
        let color_look = color.enhanced.as_ref().unwrap();
        assert_eq!(color_look.base_name, CAMERA);
        assert!(color_look.amount.is_some());
        assert_eq!(color_look.uuid.len(), 32);
        let mut bare = (**color).clone();
        bare.enhanced = None;
        bare.name = standard.name.clone();
        assert_eq!(bare, **standard);
        // Color keeps neutrals neutral and preserves black and white.
        for v in [0., 0.05, 0.18, 0.5, 0.9] {
            let out = color.finish([v; 3]);
            assert!(
                (out[0] - out[1]).abs() < 1e-4 && (out[1] - out[2]).abs() < 1e-4,
                "{v}: {out:?}"
            );
        }
        let black = color.finish([0.; 3]);
        assert!(black.iter().all(|c| c.abs() < 1e-4), "{black:?}");
        let white = color.finish([1.; 3]);
        assert!(white.iter().all(|c| (c - 1.).abs() < 1e-3), "{white:?}");
    }
    Ok(())
}

/// A file under the catalogue profile's name, camera and notice that doesn't hold
/// its bytes gets neither variation and stays at the menu's top level.
#[test]
fn another_file_with_the_same_name_gets_no_variations() -> Result<()> {
    let pinned = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &pinned)]);
    let mut changed = FORWARD;
    changed[0] = 0.7;
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("NIKON Z F.dcp"),
        dcp(CAMERA, changed, Some(LINEAR)),
    )?;
    let listed = listed_in(&[dir.path().to_path_buf()], &zf(), &cameras(catalogue));
    let names: Vec<_> = listed.profiles.iter().map(|p| p.name.as_str()).collect();
    assert!(names.contains(&CAMERA), "{names:?}");
    assert!(
        !names.iter().any(|n| n.starts_with("NIKON Z F ")),
        "{names:?}"
    );
    assert_eq!(listed.groups.entry(find(&listed, CAMERA)).group, None);
    Ok(())
}

/// A catalogue profile with a tone curve of its own keeps it: no Standard or Color,
/// and it is listed at the top level by its own name and source.
#[test]
fn a_community_profile_with_its_own_curve_is_listed_alone() -> Result<()> {
    let curved = dcp(CAMERA, FORWARD, Some(&[0., 0., 0.5, 0.6, 1., 1.]));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &curved)]);
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("NIKON Z F.dcp"), &curved)?;
    let listed = listed_in(&[dir.path().to_path_buf()], &zf(), &cameras(catalogue));
    assert!(
        !listed
            .profiles
            .iter()
            .any(|p| p.name.starts_with("NIKON Z F "))
    );
    let at = listed.groups.entry(find(&listed, CAMERA));
    assert_eq!(
        (at.group.as_deref(), at.title.as_str(), at.short),
        (None, "NIKON Z F (RawTherapee)", None)
    );
    Ok(())
}

/// Download & Apply and Apply use the file's Color, or the file when it has none, and
/// the catalogue says which before the download.
#[test]
fn the_preferred_profile_is_color() {
    let flat = dcp(CAMERA, FORWARD, Some(LINEAR));
    let curved = dcp(
        "NIKON Z F Curved",
        FORWARD,
        Some(&[0., 0., 0.5, 0.6, 1., 1.]),
    );
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &flat), ("Curved.dcp", &curved)]);
    let flat_entry = catalogue.exact(&flat).unwrap();
    let file = crate::camera_profiles::from_bytes(&flat).unwrap();
    assert_eq!(
        community::preferred(file, flat_entry).name,
        "NIKON Z F Color"
    );
    let curved_entry = catalogue.exact(&curved).unwrap();
    let file = crate::camera_profiles::from_bytes(&curved).unwrap();
    assert_eq!(community::preferred(file.clone(), curved_entry), file);
    assert!(!flat_entry.profile.own_curve);
    assert!(curved_entry.profile.own_curve);
}

/// A catalogue can't name one profile as another's Standard or Color: XMP couldn't
/// tell them apart.
#[test]
fn a_catalogue_naming_a_profile_as_anothers_variation_is_refused() {
    let sources = parse_sources(SOURCES).unwrap();
    let found = [
        ("NIKON Z F.dcp", dcp(CAMERA, FORWARD, Some(LINEAR))),
        ("Other.dcp", dcp("NIKON Z F Color", FORWARD, None)),
    ]
    .into_iter()
    .map(|(file, bytes)| Found {
        source: "rawtherapee".into(),
        file: file.into(),
        bytes,
    })
    .collect();
    let generated = generate(&sources, found).unwrap();
    let error = Catalogue::parse(SOURCES, &generated.catalogue_toml()).unwrap_err();
    assert!(
        format!("{error:#}").contains("Standard or Color"),
        "{error:#}"
    );
}

/// The shipped catalogue's variation names are reserved: no rename or LUT import
/// can take one.
#[test]
fn the_shipped_variation_names_are_reserved() {
    let entry = &crate::camera_profiles::catalogue::catalogue().entries()[0];
    for name in community::variation_names(&entry.profile.name) {
        assert!(community::reserved(&name), "{name}");
    }
    assert!(!community::reserved(&entry.profile.name));
}

/// A library DCP named as a community profile's Standard never takes its place,
/// listed before the community file or with no community file at all: Standard is
/// found by its name, so such a file would change what presets and raw defaults
/// render. It is reported instead.
#[test]
fn a_file_under_a_variations_name_is_never_listed() -> Result<()> {
    let pinned = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &pinned)]);
    let mut other = FORWARD;
    other[0] = 0.5;
    for with_file in [true, false] {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("00-other.dcp"),
            dcp("NIKON Z F Standard", other, None),
        )?;
        if with_file {
            std::fs::write(dir.path().join("NIKON Z F.dcp"), &pinned)?;
        }
        let dirs = [dir.path().to_path_buf()];
        for listed in [
            listed_in(&dirs, &zf(), &cameras(catalogue)),
            ProfileSnapshot::from_dirs_in(&dirs, catalogue).listed(&zf()),
        ] {
            let standards: Vec<_> = listed
                .profiles
                .iter()
                .filter(|p| p.name == "NIKON Z F Standard")
                .collect();
            if with_file {
                assert_eq!(standards.len(), 1);
                assert_eq!(standards[0].forward1, find(&listed, CAMERA).forward1);
            } else {
                assert!(standards.is_empty());
            }
            assert!(
                listed
                    .errors
                    .iter()
                    .any(|e| e.contains("00-other.dcp") && e.contains(community::RESERVED)),
                "{:?}",
                listed.errors
            );
        }
    }
    Ok(())
}

/// Importing a DCP under a shipped community profile's Standard or Color name is
/// refused before anything is written.
#[test]
fn importing_a_dcp_under_a_variations_name_is_refused() -> Result<()> {
    let shipped = &crate::camera_profiles::catalogue::catalogue().entries()[0].profile;
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("impostor.dcp");
    let name = format!("{} Standard", shipped.name);
    std::fs::write(&file, dcp(&name, FORWARD, None))?;
    let dest = temp.path().join("library");
    let error = import_into(std::slice::from_ref(&file), &dest, LutSpace::Srgb).unwrap_err();
    assert!(
        format!("{error:#}").contains(community::RESERVED),
        "{error:#}"
    );
    assert!(!dest.join("impostor.dcp").exists());
    Ok(())
}

/// A look XMP named `name` that applies over any camera profile: an imported LUT's.
fn look(name: &str) -> Result<String> {
    let temp = tempfile::tempdir()?;
    let cube = temp.path().join("Original.cube");
    std::fs::write(
        &cube,
        "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
    )?;
    let imported = import_into(&[cube], &temp.path().join("library"), LutSpace::Srgb)?;
    Ok(std::fs::read_to_string(&imported[0].path)?.replace("Original", name))
}

/// A look XMP can't take a variation's name either, in the library or at import: with
/// no community file installed, what names Standard or Color would find the look.
#[test]
fn a_look_under_a_variations_name_is_neither_listed_nor_imported() -> Result<()> {
    let pinned = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &pinned)]);
    let shipped = &crate::camera_profiles::catalogue::catalogue().entries()[0].profile;
    // With a camera matrix, so the looks have RAWmakase Standard to go over.
    let camera = Metadata {
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..zf()
    };
    for kind in [STANDARD, COLOR] {
        let temp = tempfile::tempdir()?;
        let name = format!("{CAMERA} {kind}");
        std::fs::write(temp.path().join("impostor.xmp"), look(&name)?)?;
        std::fs::write(temp.path().join("other.xmp"), look("Some Look")?)?;
        let dirs = [temp.path().to_path_buf()];
        for listed in [
            listed_in(&dirs, &camera, &cameras(catalogue)),
            ProfileSnapshot::from_dirs_in(&dirs, catalogue).listed(&camera),
        ] {
            assert!(listed.profiles.iter().any(|p| p.name == "Some Look"));
            assert!(listed.profiles.iter().all(|p| p.name != name), "{name}");
            assert!(
                listed
                    .errors
                    .iter()
                    .any(|e| e.contains("impostor.xmp") && e.contains(community::RESERVED)),
                "{:?}",
                listed.errors
            );
        }

        let file = temp.path().join("shipped.xmp");
        std::fs::write(&file, look(&format!("{} {kind}", shipped.name))?)?;
        let dest = temp.path().join("library");
        let error = import_into(std::slice::from_ref(&file), &dest, LutSpace::Srgb).unwrap_err();
        assert!(
            format!("{error:#}").contains(community::RESERVED),
            "{error:#}"
        );
        assert!(!dest.join("shipped.xmp").exists());
    }
    Ok(())
}

/// A copy that parses to the same profile but isn't the catalogue's exact file (here
/// with a byte added at its end) doesn't keep the exact file's Standard and Color out,
/// whichever is found first.
#[test]
fn a_padded_copy_does_not_hide_the_exact_files_variations() -> Result<()> {
    let pinned = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &pinned)]);
    let mut padded = pinned.clone();
    padded.push(0);
    for copy in ["00-padded.dcp", "zz-padded.dcp"] {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("NIKON Z F.dcp"), &pinned)?;
        std::fs::write(dir.path().join(copy), &padded)?;
        let dirs = [dir.path().to_path_buf()];
        for listed in [
            listed_in(&dirs, &zf(), &cameras(catalogue)),
            ProfileSnapshot::from_dirs_in(&dirs, catalogue).listed(&zf()),
        ] {
            for name in [CAMERA, "NIKON Z F Standard", "NIKON Z F Color"] {
                let count = listed.profiles.iter().filter(|p| p.name == name).count();
                assert_eq!(count, 1, "{copy}: {name}");
            }
            let flat = listed.groups.entry(find(&listed, CAMERA));
            assert_eq!(flat.short.as_deref(), Some(FLAT), "{copy}");
        }
    }
    Ok(())
}

/// A DNG that embeds a profile under the community file's name and camera hides the
/// file's Flat, which it repeats by name, but not its Standard and Color, which it
/// doesn't have.
#[test]
fn an_embedded_profile_of_the_same_name_keeps_the_variations() -> Result<()> {
    let pinned = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &pinned)]);
    let mut other = FORWARD;
    other[0] = 0.5;
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("NIKON Z F.dcp"), &pinned)?;
    let dirs = [dir.path().to_path_buf()];
    for (embedded, flat) in [
        (pinned.clone(), true),
        (dcp(CAMERA, other, Some(LINEAR)), false),
    ] {
        let m = Metadata {
            embedded_dcp: Some(embedded.into()),
            ..zf()
        };
        for listed in [
            listed_in(&dirs, &m, &cameras(catalogue)),
            ProfileSnapshot::from_dirs_in(&dirs, catalogue).listed(&m),
        ] {
            for name in [CAMERA, "NIKON Z F Standard", "NIKON Z F Color"] {
                let count = listed.profiles.iter().filter(|p| p.name == name).count();
                assert_eq!(count, 1, "{name}");
            }
            // The embedded profile is the submenu's Flat only when it is the same one.
            let entry = listed.groups.entry(find(&listed, CAMERA));
            assert_eq!(entry.short.as_deref() == Some(FLAT), flat);
        }
    }
    Ok(())
}

/// The Color look turns skin that green surroundings pushed toward yellow back
/// toward orange, leaves evenly lit skin close to the hue the profile measured, and
/// never folds two hues over each other.
#[test]
fn color_warms_yellowed_skin_and_leaves_lit_skin_alone() {
    let bytes = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &bytes)]);
    let file = crate::camera_profiles::from_bytes(&bytes).unwrap();
    let color = community::preferred(file, catalogue.exact(&bytes).unwrap());
    let table = color.enhanced.unwrap().table.unwrap();
    let [hues, saturations, values] = table.dims;
    let step = 360. / hues as f32;
    // Hue shift in degrees of a saturated mid-tone, where the look is at full strength.
    let shift = |hue: usize| {
        table.data[(values / 2 * hues + hue % hues) * saturations + saturations / 2][0]
    };
    let at = |degrees: f32| shift((degrees / step).round() as usize);
    assert!((-3. ..=-2.).contains(&at(40.)), "{}", at(40.));
    for lit in [25., 30.] {
        assert!(at(lit).abs() <= 0.6, "{lit}: {}", at(lit));
    }
    for hue in 0..hues {
        assert!(step + shift(hue + 1) - shift(hue) > 0., "hue {hue} folds");
    }
}

/// Color calms skin more than colours no band touches, but not so far that faces turn
/// pale.
#[test]
fn color_calms_skin_more_than_other_colors() {
    let bytes = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &bytes)]);
    let file = crate::camera_profiles::from_bytes(&bytes).unwrap();
    let color = community::preferred(file, catalogue.exact(&bytes).unwrap());
    let table = color.enhanced.unwrap().table.unwrap();
    let [hues, saturations, values] = table.dims;
    // Saturation scale of a mid-tone, where the look is at full strength.
    let scale = |degrees: f32| {
        let hue = (degrees * hues as f32 / 360.).round() as usize;
        table.data[(values / 2 * hues + hue) * saturations + saturations / 2][1]
    };
    let untouched = scale(160.);
    for skin in [15., 20., 25., 30.] {
        let calmed = scale(skin) / untouched;
        assert!((0.86..=0.95).contains(&calmed), "{skin}: {calmed}");
    }
}

/// Color is visibly deeper than Standard in the shadows and close to it from mid grey
/// up, and keeps shadow detail apart, also with Profile Amount at its most.
#[test]
fn color_deepens_shadows_without_blocking_them() {
    let bytes = dcp(CAMERA, FORWARD, Some(LINEAR));
    let catalogue = catalogue_of(&[("NIKON Z F.dcp", &bytes)]);
    let file = crate::camera_profiles::from_bytes(&bytes).unwrap();
    let color = community::preferred(file, catalogue.exact(&bytes).unwrap());
    let look = color.enhanced.unwrap();
    // The look's curve on an sRGB-encoded grey, in 8-bit levels.
    let change = |level: f32| (look.curve().evaluate(level / 255.) * 255.) - level;
    for shadow in [30., 45., 60.] {
        assert!(
            (-13. ..=-7.).contains(&change(shadow)),
            "{shadow}: {}",
            change(shadow)
        );
    }
    for lit in [128., 160., 200., 240.] {
        assert!(change(lit).abs() <= 4., "{lit}: {}", change(lit));
    }
    for (amount, least) in [(1., 0.5), (2., 0.25)] {
        let look = look.at_amount(amount);
        for level in 0..255 {
            let [a, b] = [level, level + 1].map(|v| look.curve().evaluate(v as f32 / 255.));
            assert!(
                (b - a) * 255. >= least,
                "{level} at {amount}: {}",
                (b - a) * 255.
            );
        }
    }
}
