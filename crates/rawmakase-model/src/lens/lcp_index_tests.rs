//! The imported profiles read through the index match photos as they did
//! when every file was parsed whole, and imports, removals and changes take
//! effect on the next read.
use super::*;
use std::path::Path;

/// Matching as it was before the index, over every entry of every file,
/// kept as it was written (`lens::lcp` at 831359c6d), to compare with.
mod before {
    use super::super::{
        FileLens, camera_distortion, crop_factor, key, lens_count, lens_key, maker,
    };
    use crate::camera_data::Metadata;
    use crate::optics::lcp::Entry;
    use std::collections::{HashMap, HashSet};

    pub(super) fn has_model(e: &Entry, m: &Metadata) -> bool {
        e.distortion.is_some()
            || e.vignette.is_some()
            || (e.red.is_some() && e.blue.is_some())
            || (e.prefer_metadata_distortion && camera_distortion(m).is_some())
    }
    pub(super) fn lens_matches(e: &Entry, m: &Metadata) -> bool {
        let lens = lens_key(&m.lens_model);
        if !lens.is_empty() {
            return e.lens.iter().any(|l| lens_key(l) == lens);
        }
        lens_id_matches(e, m)
    }
    pub(super) fn lens_id_matches(e: &Entry, m: &Metadata) -> bool {
        m.lens_model.is_empty()
            && m.lens_id != 0
            && e.lens_id == Some(m.lens_id)
            && maker(&e.make) == maker(&m.make)
            && lens_info_agrees(e, m)
    }
    fn lens_info_agrees(e: &Entry, m: &Metadata) -> bool {
        match (e.lens_info, m.lens_info) {
            (Some(a), Some(b)) => a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.05),
            _ => true,
        }
    }
    pub(super) fn make_rank(e: &Entry, m: &Metadata) -> Option<u8> {
        const MOUNTS: [&[&str]; 2] = [
            &["sigma", "panasonic", "leica"],
            &["olympus", "om digital", "panasonic"],
        ];
        let (profile, camera) = (key(&e.make), key(&m.make));
        if crop_factor(m).is_some_and(|c| e.sensor_factor > c * 1.1) {
            return None;
        }
        if profile.is_empty() || profile == camera || camera.contains(&profile) {
            return Some(0);
        }
        Some(
            if MOUNTS.iter().any(|makes| {
                makes.iter().any(|k| profile.contains(k))
                    && makes.iter().any(|k| camera.contains(k))
            }) {
                1
            } else {
                2
            },
        )
    }

    /// One imported file, its entries all parsed.
    pub(super) struct Profile {
        pub(super) filename: String,
        pub(super) name: String,
        pub(super) lens_make: String,
        pub(super) lens_model: String,
        pub(super) entries: Vec<Entry>,
    }
    impl Profile {
        pub(super) fn new(filename: String, entries: Vec<Entry>) -> Self {
            let first = |get: fn(&Entry) -> &str| {
                entries
                    .iter()
                    .map(get)
                    .find(|v| !v.is_empty())
                    .unwrap_or_default()
                    .to_string()
            };
            let lens_model = Some(first(|e| &e.name))
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| first(|e| e.lens.first().map_or("", String::as_str)));
            let name = Some(first(|e| &e.profile_name))
                .filter(|v| !v.is_empty())
                .or_else(|| Some(lens_model.clone()).filter(|v| !v.is_empty()))
                .unwrap_or_else(|| filename.trim_end_matches(".lcp").to_string());
            let lens_make = lens_model
                .split_whitespace()
                .next()
                .map(str::to_string)
                .unwrap_or_else(|| first(|e| &e.make));
            Self {
                filename,
                name,
                lens_make,
                lens_model,
                entries,
            }
        }
        pub(super) fn usable(&self) -> impl Iterator<Item = &Entry> {
            let raw = self.entries.iter().any(|e| e.raw);
            self.entries.iter().filter(move |e| e.raw || !raw)
        }
        pub(super) fn has_raw(&self) -> bool {
            self.entries.iter().any(|e| e.raw)
        }
    }

    fn shared_lens_ids(profiles: &[Profile], m: &Metadata) -> HashSet<u32> {
        let mut lenses: HashMap<u32, Vec<FileLens>> = HashMap::new();
        for p in profiles {
            let mut file: HashMap<(u32, String), HashSet<String>> = HashMap::new();
            for e in &p.entries {
                let Some(id) = e.lens_id else { continue };
                if maker(&e.make) != maker(&m.make) || !lens_info_agrees(e, m) {
                    continue;
                }
                let lens = e
                    .lens
                    .iter()
                    .map(|l| lens_key(l))
                    .collect::<Vec<_>>()
                    .join("|");
                let display = file.entry((id, lens)).or_default();
                let name = e.name.split_whitespace().collect::<String>().to_lowercase();
                if !name.is_empty() {
                    display.insert(name);
                }
            }
            for ((id, lens), display) in file {
                lenses
                    .entry(id)
                    .or_default()
                    .push(FileLens { lens, display });
            }
        }
        lenses
            .into_iter()
            .filter(|(_, lenses)| lens_count(lenses) > 1)
            .map(|(id, _)| id)
            .collect()
    }

    /// The photo's candidates, as indices of `profiles` with their lens
    /// ranks, and their menu order.
    pub(super) fn for_photo(
        profiles: &[Profile],
        m: &Metadata,
    ) -> (Vec<(usize, Option<u8>)>, Vec<usize>) {
        let shared = shared_lens_ids(profiles, m);
        let identifies = |e: &Entry| {
            lens_matches(e, m) && !(shared.contains(&m.lens_id) && lens_id_matches(e, m))
        };
        let fits: Vec<usize> = (0..profiles.len())
            .filter(|&i| {
                profiles[i]
                    .usable()
                    .any(|e| has_model(e, m) && make_rank(e, m).is_some())
            })
            .collect();
        let raw_lenses: HashSet<String> = fits
            .iter()
            .map(|&i| &profiles[i])
            .filter(|q| q.has_raw())
            .flat_map(|q| q.entries.iter().flat_map(|e| &e.lens))
            .map(|l| lens_key(l))
            .collect();
        let shadowed = |p: &Profile| {
            !p.has_raw()
                && p.entries
                    .iter()
                    .flat_map(|e| &e.lens)
                    .any(|k| raw_lenses.contains(&lens_key(k)))
        };
        let candidates: Vec<(usize, Option<u8>)> = fits
            .iter()
            .copied()
            .filter(|&i| !shadowed(&profiles[i]))
            .map(|i| {
                let rank = profiles[i]
                    .usable()
                    .filter(|e| has_model(e, m) && identifies(e))
                    .filter_map(|e| make_rank(e, m))
                    .min();
                (i, rank)
            })
            .collect();
        let mut menu: Vec<usize> = (0..candidates.len()).collect();
        menu.sort_by(|&a, &b| {
            let (a, b) = (&profiles[candidates[a].0], &profiles[candidates[b].0]);
            (&a.lens_make, &a.lens_model, &a.name, &a.filename).cmp(&(
                &b.lens_make,
                &b.lens_model,
                &b.name,
                &b.filename,
            ))
        });
        (candidates, menu)
    }
    /// [`PhotoProfiles::lens_by_id`](crate::optics::lcp::PhotoProfiles) over
    /// `for_photo`'s candidates.
    pub(super) fn lens_by_id<'a>(
        profiles: &'a [Profile],
        candidates: &[(usize, Option<u8>)],
        m: &Metadata,
    ) -> Option<&'a str> {
        if !m.lens_model.is_empty() || m.lens_id == 0 {
            return None;
        }
        let mut matching: Vec<&(usize, Option<u8>)> =
            candidates.iter().filter(|c| c.1.is_some()).collect();
        matching.sort_by_key(|c| c.1);
        matching
            .into_iter()
            .flat_map(|c| profiles[c.0].usable())
            .filter(|e| lens_id_matches(e, m))
            .find_map(|e| e.lens.first())
            .map(String::as_str)
    }
}

/// An LCP of `entries`, each `(make, lens, lens_id, lens_info, name, raw,
/// sensor factor, focal, distortion)`; a distortion of `None` leaves the
/// entry without a correction model.
#[allow(clippy::type_complexity)]
fn lcp(
    entries: &[(
        &str,
        &str,
        Option<&str>,
        Option<&str>,
        &str,
        bool,
        f32,
        f32,
        Option<f32>,
    )],
) -> String {
    let mut out = String::from(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">
<photoshop:CameraProfiles><rdf:Seq>"#,
    );
    for (make, lens, id, info, name, raw, factor, focal, distortion) in entries {
        let id = id.map_or_else(String::new, |v| format!(" stCamera:LensID=\"{v}\""));
        let info = info.map_or_else(String::new, |v| format!(" stCamera:LensInfo=\"{v}\""));
        let raw = if *raw { "True" } else { "False" };
        let model = distortion.map_or_else(String::new, |k1| {
            format!(
                r#"<stCamera:PerspectiveModel><rdf:Description stCamera:RadialDistortParam1="{k1}">
<stCamera:VignetteModel stCamera:VignetteModelParam1="-0.3"/></rdf:Description></stCamera:PerspectiveModel>"#
            )
        });
        out += &format!(
            r#"<rdf:li><rdf:Description stCamera:Make="{make}" stCamera:CameraRawProfile="{raw}" stCamera:Lens="{lens}"{id}{info}
 stCamera:LensPrettyName="{name}" stCamera:ProfileName="Adobe ({name})" stCamera:SensorFormatFactor="{factor}"
 stCamera:FocalLength="{focal}" stCamera:ApertureValue="2">{model}</rdf:Description></rdf:li>"#
        );
    }
    out + "</rdf:Seq></photoshop:CameraProfiles></rdf:Description></rdf:RDF></x:xmpmeta>"
}

/// Profiles that exercise each rule of matching: zooms with entries at
/// several focal lengths, raw and non-raw files of one lens, a Nikon lens ID
/// two lenses share, a Pentax one, Canon's mount spacing, mount-sharing makes,
/// a smaller sensor's profile, entries without a model, names that differ
/// only in case, and a file that doesn't parse.
fn synthetic(dir: &Path) {
    let files: Vec<(&str, String)> = vec![
        (
            "Sony (FE 24-70mm F2.8 GM) - RAW.lcp",
            lcp(&[
                (
                    "SONY",
                    "FE 24-70mm F2.8 GM",
                    None,
                    None,
                    "Sony FE 24-70mm F2.8 GM",
                    true,
                    1.,
                    24.,
                    Some(-0.1),
                ),
                (
                    "SONY",
                    "FE 24-70mm F2.8 GM",
                    None,
                    None,
                    "Sony FE 24-70mm F2.8 GM",
                    true,
                    1.,
                    50.,
                    Some(0.02),
                ),
                (
                    "SONY",
                    "FE 24-70mm F2.8 GM",
                    None,
                    None,
                    "Sony FE 24-70mm F2.8 GM",
                    true,
                    1.,
                    70.,
                    Some(0.04),
                ),
            ]),
        ),
        (
            "Sony (FE 24-70mm F2.8 GM).lcp",
            lcp(&[(
                "SONY",
                "FE 24-70mm F2.8 GM",
                None,
                None,
                "Sony FE 24-70mm F2.8 GM",
                false,
                1.,
                24.,
                Some(-0.2),
            )]),
        ),
        (
            "Nikon (AF-S 35mm f1.8G).lcp",
            lcp(&[(
                "NIKON CORPORATION",
                "AF-S DX Nikkor 35mm f/1.8G",
                Some("165"),
                Some("35/1 35/1 18/10 18/10"),
                "Nikon AF-S DX 35mm f/1.8G",
                true,
                1.5,
                35.,
                Some(0.01),
            )]),
        ),
        (
            "Nikon (AF-S 105mm f1.4E).lcp",
            lcp(&[(
                "NIKON CORPORATION",
                "AF-S Nikkor 105mm f/1.4E ED",
                Some("165"),
                Some("105/1 105/1 14/10 14/10"),
                "Nikon AF-S 105mm f/1.4E",
                true,
                1.,
                105.,
                Some(0.0),
            )]),
        ),
        (
            "Nikon (18-200mm VR).lcp",
            lcp(&[
                (
                    "NIKON CORPORATION",
                    "18.0-200.0 mm f/3.5-5.6",
                    Some("139"),
                    None,
                    "Nikon 18-200mm VR",
                    true,
                    1.5,
                    18.,
                    Some(-0.05),
                ),
                (
                    "NIKON CORPORATION",
                    "18.0-200.0 mm f/3.5-5.6",
                    Some("139"),
                    None,
                    "Nikon 18-200mm VR",
                    true,
                    1.5,
                    200.,
                    Some(0.03),
                ),
            ]),
        ),
        (
            "Nikon (18-200mm VR II).lcp",
            lcp(&[(
                "NIKON CORPORATION",
                "18.0-200.0 mm f/3.5-5.6",
                Some("139"),
                None,
                "Nikon 18-200mm VR II",
                true,
                1.5,
                18.,
                Some(-0.06),
            )]),
        ),
        (
            "Pentax (DA 21mm).lcp",
            lcp(&[(
                "RICOH IMAGING COMPANY, LTD.",
                "smc PENTAX-DA 21mm F3.2 AL Limited",
                Some("4 252"),
                None,
                "Pentax DA 21mm",
                true,
                1.5,
                21.,
                Some(-0.02),
            )]),
        ),
        (
            "Canon (EF-S 18-55mm).lcp",
            lcp(&[(
                "Canon",
                "EF-S18-55mm f/3.5-5.6 IS",
                None,
                None,
                "Canon EF-S 18-55mm IS",
                true,
                1.6,
                18.,
                Some(-0.08),
            )]),
        ),
        (
            "Canon (EF-S 18-55mm II).lcp",
            lcp(&[(
                "Canon",
                "EF-S18-55mm f/3.5-5.6 IS II",
                None,
                None,
                "Canon EF-S 18-55mm IS II",
                true,
                1.6,
                18.,
                Some(-0.07),
            )]),
        ),
        (
            "Sigma (35mm F1.4 DG DN) - RAW.lcp",
            lcp(&[(
                "SIGMA",
                "35mm F1.4 DG DN | Art 021",
                None,
                None,
                "Sigma 35mm F1.4 DG DN A021",
                true,
                1.,
                35.,
                Some(0.01),
            )]),
        ),
        (
            "Olympus (12-40mm).lcp",
            lcp(&[(
                "OLYMPUS IMAGING CORP.",
                "OLYMPUS M.12-40mm F2.8",
                None,
                None,
                "Olympus M.Zuiko 12-40mm F2.8",
                true,
                2.,
                12.,
                Some(-0.04),
            )]),
        ),
        (
            "Panasonic (Leica 25mm).lcp",
            lcp(&[
                (
                    "Panasonic",
                    "LEICA DG SUMMILUX 25/F1.4",
                    None,
                    None,
                    "Panasonic Leica 25mm F1.4",
                    true,
                    2.,
                    25.,
                    None,
                ),
                (
                    "Panasonic",
                    "LEICA DG SUMMILUX 25/F1.4",
                    None,
                    None,
                    "Panasonic Leica 25mm F1.4",
                    true,
                    2.,
                    25.,
                    Some(0.02),
                ),
            ]),
        ),
        (
            "Unnamed.lcp",
            lcp(&[(
                "",
                "Mystery 50mm",
                None,
                None,
                "",
                false,
                1.,
                50.,
                Some(0.01),
            )]),
        ),
        (
            "SONY (FE 24-70mm F2.8 GM) - raw.LCP",
            test_profile("SONY", "FE 24-70mm F2.8 GM", "dup", 0., 0.),
        ),
        ("Broken.lcp", "<not a profile/>".to_string()),
        ("Sony (FE 55mm F1.8 ZA) - RAW.lcp", interleaved()),
    ];
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
}

/// A profile whose entries' identities interleave (raw, not raw, raw
/// again), with alternate lens names, chromatic models and an entry that
/// defers distortion to the camera's own (PreferMetadataDistort).
fn interleaved() -> String {
    let entry = |raw: &str, focal: u32, extra: &str| {
        format!(
            r#"<rdf:li><rdf:Description stCamera:Make="SONY" stCamera:CameraRawProfile="{raw}" stCamera:Lens="FE 55mm F1.8 ZA"
 stCamera:LensPrettyName="Sony FE 55mm F1.8 ZA" stCamera:ProfileName="Adobe (Sony FE 55mm F1.8 ZA)"
 stCamera:SensorFormatFactor="1" stCamera:FocalLength="{focal}" stCamera:ApertureValue="2"{extra}>
 <stCamera:AlternateLensNames><rdf:Seq><rdf:li>55mm F1.8 ZA</rdf:li><rdf:li>Sonnar T* FE 55mm F1.8 ZA</rdf:li></rdf:Seq></stCamera:AlternateLensNames>
 <stCamera:PerspectiveModel><rdf:Description stCamera:RadialDistortParam1="0.05">
  <stCamera:VignetteModel stCamera:VignetteModelParam1="-0.4"/>
  <stCamera:ChromaticRedGreenModel stCamera:ScaleFactor="1.0003" stCamera:RadialDistortParam1="0.001"/>
  <stCamera:ChromaticBlueGreenModel stCamera:ScaleFactor="0.9998" stCamera:RadialDistortParam1="-0.001"/>
 </rdf:Description></stCamera:PerspectiveModel></rdf:Description></rdf:li>"#
        )
    };
    let prefer = r#" stCamera:PreferMetadataDistort="True""#;
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">
<photoshop:CameraProfiles><rdf:Seq>{}{}{}{}</rdf:Seq></photoshop:CameraProfiles></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        entry("True", 55, ""),
        entry("False", 55, ""),
        entry("True", 56, prefer),
        entry("True", 54, ""),
    )
}

/// Photos to match: for each profile identity, a photo of its lens by name
/// (each of its names), by lens ID alone, with Canon's spacing, on a smaller
/// sensor and on other makes; and photos of lenses nothing profiles.
fn photos(library: &[before::Profile], every: usize) -> Vec<Metadata> {
    let mut out = Vec::new();
    let base = |make: &str| Metadata {
        make: make.to_string(),
        model: "Camera".into(),
        focal: 35.,
        aperture: 2.8,
        width: 6000,
        height: 4000,
        ..Default::default()
    };
    let mut seen = Vec::new();
    for e in library.iter().flat_map(|p| &p.entries) {
        let identity = e.identity();
        if seen.contains(&identity) {
            continue;
        }
        seen.push(identity);
        if (seen.len() - 1) % every != 0 {
            continue;
        }
        for lens in &e.lens {
            let mut m = base(&e.make);
            m.lens_model = lens.clone();
            m.focal = e.focal;
            out.push(m.clone());
            m.lens_model = lens.replacen("EF-S", "EF-S ", 1);
            out.push(m.clone());
            m.focal_35mm = e.focal;
            out.push(m.clone());
            m.focal_35mm = 0.;
            for make in [
                "Panasonic",
                "SIGMA",
                "OM Digital Solutions",
                "Leica",
                "FUJIFILM",
            ] {
                m.make = make.into();
                out.push(m.clone());
            }
        }
        if let Some(id) = e.lens_id {
            let mut m = base(&e.make);
            m.lens_id = id;
            m.lens_info = e.lens_info;
            out.push(m.clone());
            m.lens_info = Some([10., 20., 4., 4.]);
            out.push(m);
        }
    }
    for make in [
        "SONY",
        "NIKON CORPORATION",
        "Canon",
        "RICOH IMAGING COMPANY, LTD.",
    ] {
        let mut m = base(make);
        m.lens_model = "No Such Lens 1mm".into();
        out.push(m.clone());
        m.lens_model.clear();
        m.lens_id = 999;
        out.push(m);
    }
    out
}

/// `dir`'s profiles parsed whole, as the library read them before.
fn parsed_whole(dir: &Path) -> Vec<before::Profile> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lcp")))
        .collect();
    paths.sort();
    let mut out: Vec<before::Profile> = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if out.iter().any(|p| p.filename.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(entries) = parse(&text) {
            out.push(before::Profile::new(name, entries));
        }
    }
    out
}

/// Each photo of `photos` matched by `library` as `whole` matched it: the
/// same candidates in the same order, lens ranks, menu order, names, Auto's
/// choice, the lens named by ID and each candidate's correction; and each
/// entry's matching facts the same read from its identity.
fn assert_matches_as_before(library: &Library, whole: &[before::Profile], photos: &[Metadata]) {
    // The rules read nothing of an entry but its identity, so one entry of
    // each identity of each file stands for the rest.
    let representatives: Vec<&Entry> = whole
        .iter()
        .flat_map(|p| {
            let mut seen: Vec<crate::optics::lcp::Identity> = Vec::new();
            p.entries.iter().filter(move |e| {
                let identity = e.identity();
                let new = !seen.contains(&identity);
                seen.push(identity);
                new
            })
        })
        .collect();
    assert_eq!(
        library
            .profiles
            .iter()
            .map(|p| &p.filename)
            .collect::<Vec<_>>(),
        whole.iter().map(|p| &p.filename).collect::<Vec<_>>()
    );
    for (p, w) in library.profiles.iter().zip(whole) {
        assert_eq!(
            (&p.name, &p.lens_make, &p.lens_model),
            (&w.name, &w.lens_make, &w.lens_model),
            "{}",
            p.filename
        );
    }
    for m in photos {
        let new = library.for_photo(m);
        let (candidates, menu) = before::for_photo(whole, m);
        let what = format!(
            "{} {:?} {} {}",
            m.make, m.lens_model, m.lens_id, m.focal_35mm
        );
        assert_eq!(
            new.all()
                .iter()
                .map(|c| (c.profile.filename.as_str(), c.lens_rank))
                .collect::<Vec<_>>(),
            candidates
                .iter()
                .map(|&(i, rank)| (whole[i].filename.as_str(), rank))
                .collect::<Vec<_>>(),
            "{what}"
        );
        assert_eq!(
            new.in_menu_order()
                .map(|c| c.profile.filename.as_str())
                .collect::<Vec<_>>(),
            menu.iter()
                .map(|&i| whole[candidates[i].0].filename.as_str())
                .collect::<Vec<_>>(),
            "{what}"
        );
        assert_eq!(
            new.lens_by_id(m),
            before::lens_by_id(whole, &candidates, m),
            "{what}"
        );
        // Each candidate of the lens, and a few of the others a camera lists
        // (over a thousand for one with Adobe's whole library).
        let others = candidates
            .iter()
            .filter(|c| c.1.is_none())
            .nth(4)
            .map(|c| c.0);
        for (c, &(i, rank)) in new.all().iter().zip(&candidates) {
            if rank.is_none() && others.is_some_and(|last| i > last) {
                continue;
            }
            let which = if rank.is_some() {
                LensEntries::ThisLens
            } else {
                LensEntries::Any
            };
            assert_eq!(
                c.correction(m),
                correction_from(&whole[i].entries, m, which).as_ref(),
                "{what} {}",
                c.profile.filename
            );
        }
        let mut matching: Vec<&(usize, Option<u8>)> =
            candidates.iter().filter(|c| c.1.is_some()).collect();
        matching.sort_by_key(|c| c.1);
        let auto = matching
            .into_iter()
            .find(|c| correction_from(&whole[c.0].entries, m, LensEntries::ThisLens).is_some());
        assert_eq!(
            new.auto(m).map(|c| c.profile.filename.as_str()),
            auto.map(|c| whole[c.0].filename.as_str()),
            "{what}"
        );
        for &e in &representatives {
            let identity = e.identity();
            assert_eq!(identity.has_model(m), before::has_model(e, m));
            assert_eq!(lens_matches(&identity, m), before::lens_matches(e, m));
            assert_eq!(lens_id_matches(&identity, m), before::lens_id_matches(e, m));
            assert_eq!(make_rank(&identity, m), before::make_rank(e, m));
        }
    }
}

fn at(dir: &Path, build: &str) -> index::IndexAt {
    index::IndexAt {
        path: dir.join("index.json"),
        build: build.into(),
    }
}

/// Matching from the index gives what parsing every file gave: read once
/// to make the index, then from the index alone.
#[test]
fn profiles_read_through_the_index_match_as_before() {
    let profiles = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    synthetic(profiles.path());
    let dirs = [profiles.path().to_path_buf()];
    let whole = parsed_whole(profiles.path());
    // All but the file that doesn't parse and the name repeated in another case.
    assert_eq!(whole.len(), 14);
    let interleaved = whole
        .iter()
        .find(|p| p.filename == "Sony (FE 55mm F1.8 ZA) - RAW.lcp")
        .unwrap();
    assert_eq!(interleaved.entries.len(), 4);
    assert_eq!(
        crate::optics::lcp::identities(&interleaved.entries).len(),
        3
    );
    assert!(
        interleaved
            .entries
            .iter()
            .all(|e| e.lens.len() == 3 && e.red.is_some())
    );
    let photos = photos(&whole, 1);
    let at = at(cache.path(), "build");
    // Made, then read.
    for _ in 0..2 {
        let library = Library::load(&stamp(&dirs), Some(&at));
        assert_matches_as_before(&library, &whole, &photos);
    }
    assert!(at.path.exists());
    // Without an index too.
    assert_matches_as_before(&Library::load(&stamp(&dirs), None), &whole, &photos);
}

/// The same comparison over a real library, such as Adobe's 3,024 profiles:
/// `RAWMAKASE_LCP_DIR` names its folder, and `RAWMAKASE_LCP_EVERY` (25 by
/// default) how many of its lens identities to take one photo of.
#[test]
#[ignore = "Set RAWMAKASE_LCP_DIR to a folder of LCP files"]
fn a_real_library_read_through_the_index_matches_as_before() {
    let dir = PathBuf::from(std::env::var("RAWMAKASE_LCP_DIR").expect("RAWMAKASE_LCP_DIR"));
    let every = std::env::var("RAWMAKASE_LCP_EVERY").map_or(25, |v| v.parse().unwrap());
    let cache = tempfile::tempdir().unwrap();
    let dirs = [dir.clone()];
    let start = std::time::Instant::now();
    let whole = parsed_whole(&dir);
    eprintln!(
        "{} profiles parsed whole in {:?}",
        whole.len(),
        start.elapsed()
    );
    let photos = photos(&whole, every);
    let at = at(cache.path(), "build");
    for read in ["made", "read"] {
        let start = std::time::Instant::now();
        let library = Library::load(&stamp(&dirs), Some(&at));
        eprintln!("index {read} in {:?}", start.elapsed());
        let start = std::time::Instant::now();
        assert_matches_as_before(&library, &whole, &photos);
        eprintln!("{} photos compared in {:?}", photos.len(), start.elapsed());
    }
}

/// A profile found in the index isn't read until a photo uses it: one made
/// unreadable after the index was written is still listed, and only its
/// correction is missing.
#[cfg(unix)]
#[test]
fn an_indexed_profile_is_read_only_when_a_photo_uses_it() {
    use std::os::unix::fs::PermissionsExt;
    let profiles = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let path = profiles.path().join("Testcam (35mm F2).lcp");
    std::fs::write(
        &path,
        test_profile("Testcam", "35mm F2", "Adobe (Testcam 35mm F2)", -0.05, -0.5),
    )
    .unwrap();
    let dirs = [profiles.path().to_path_buf()];
    let at = at(cache.path(), "build");
    let m = Metadata {
        make: "Testcam".into(),
        lens_model: "35mm F2".into(),
        focal: 35.,
        aperture: 2.,
        width: 600,
        height: 400,
        ..Default::default()
    };
    let _ = Library::load(&stamp(&dirs), Some(&at));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&path).is_ok() {
        // Running as root: permissions don't stop a read.
        return;
    }
    let photo = Library::load(&stamp(&dirs), Some(&at)).for_photo(&m);
    let auto = photo.all().first().expect("listed from the index");
    assert_eq!(auto.profile.filename, "Testcam (35mm F2).lcp");
    assert_eq!(auto.lens_rank, Some(0));
    assert!(auto.correction(&m).is_none(), "read");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let photo = Library::load(&stamp(&dirs), Some(&at)).for_photo(&m);
    assert!(photo.auto(&m).is_some());
}

/// An index another build wrote, or one that doesn't read, is made again
/// from the files.
#[test]
fn another_build_s_index_is_made_again() {
    let profiles = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let dirs = [profiles.path().to_path_buf()];
    let name = |library: &Library| {
        library
            .profiles
            .iter()
            .map(|p| p.lens_model.clone())
            .collect::<Vec<_>>()
    };
    let path = profiles.path().join("a.lcp");
    std::fs::write(&path, test_profile("Testcam", "35mm F2", "A", 0., 0.)).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let _ = Library::load(&stamp(&dirs), Some(&at(cache.path(), "one")));
    // The same size and time, another lens: only a new read finds it.
    std::fs::write(&path, test_profile("Testcam", "36mm F2", "A", 0., 0.)).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(
        name(&Library::load(
            &stamp(&dirs),
            Some(&at(cache.path(), "one"))
        )),
        ["Testcam 35mm F2"]
    );
    assert_eq!(
        name(&Library::load(
            &stamp(&dirs),
            Some(&at(cache.path(), "two"))
        )),
        ["Testcam 36mm F2"]
    );
    std::fs::write(cache.path().join("index.json"), b"{ not json").unwrap();
    std::fs::write(&path, test_profile("Testcam", "37mm F2", "A", 0., 0.)).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(
        name(&Library::load(
            &stamp(&dirs),
            Some(&at(cache.path(), "two"))
        )),
        ["Testcam 37mm F2"]
    );
}

/// Profiles imported, removed or replaced are seen through the index, in the
/// same `Profiles` and in a new one, as the app and the command line read
/// them: by the next read, or for a file rewritten in place by the first read
/// after [`LibraryCache::RECHECK`].
#[test]
fn imports_and_removals_take_effect_at_once_and_rewrites_within_the_recheck() {
    let data = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let index = cache.path().join("lens-profiles-index.json");
    let profiles =
        || Profiles::in_data_dirs(&[data.path().to_path_buf()]).indexed_at(index.clone(), "build");
    let app = profiles();
    let lenses = |library: Arc<Library>| {
        let mut names: Vec<String> = library
            .profiles
            .iter()
            .map(|p| p.lens_model.clone())
            .collect();
        names.sort();
        names
    };
    assert!(lenses(app.current()).is_empty());
    let dir = data.path().join("lens-profiles");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a.lcp"),
        test_profile("Testcam", "35mm F2", "A", 0., 0.),
    )
    .unwrap();
    std::fs::write(
        dir.join("b.lcp"),
        test_profile("Testcam", "50mm F1.4", "B", 0., 0.),
    )
    .unwrap();
    assert_eq!(
        lenses(app.current()),
        ["Testcam 35mm F2", "Testcam 50mm F1.4"]
    );
    assert_eq!(
        lenses(profiles().current()),
        ["Testcam 35mm F2", "Testcam 50mm F1.4"]
    );
    assert!(index.exists());
    std::fs::remove_file(dir.join("a.lcp")).unwrap();
    assert_eq!(lenses(app.current()), ["Testcam 50mm F1.4"]);
    assert_eq!(lenses(profiles().current()), ["Testcam 50mm F1.4"]);
    std::fs::write(
        dir.join("b.lcp"),
        test_profile("Testcam", "85mm F1.8 replaced", "B", 0., 0.),
    )
    .unwrap();
    // Written in place, which leaves the folder as it was: the library in use
    // sees it once its recheck is due; a new one reads it at once.
    let later = std::time::Instant::now() + LibraryCache::RECHECK;
    let settled_wall = SystemTime::now() + LibraryCache::SETTLED + Duration::from_secs(1);
    let seen = app
        .0
        .cache
        .current_at(&app.0.dirs, app.0.index.as_ref(), later, settled_wall);
    assert_eq!(lenses(seen), ["Testcam 85mm F1.8 replaced"]);
    assert_eq!(lenses(profiles().current()), ["Testcam 85mm F1.8 replaced"]);
}

/// A run that finds nothing changed leaves the index as it was, though a
/// `.lcp` it can't read (here a folder) is tried again on each run.
#[cfg(unix)]
#[test]
fn an_unchanged_run_leaves_the_index_alone() {
    use std::os::unix::fs::MetadataExt;
    let profiles = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    std::fs::write(
        profiles.path().join("a.lcp"),
        test_profile("Testcam", "35mm F2", "A", 0., 0.),
    )
    .unwrap();
    std::fs::create_dir(profiles.path().join("not a file.lcp")).unwrap();
    let dirs = [profiles.path().to_path_buf()];
    let at = at(cache.path(), "build");
    let _ = Library::load(&stamp(&dirs), Some(&at));
    let written = std::fs::metadata(&at.path).unwrap().ino();
    let library = Library::load(&stamp(&dirs), Some(&at));
    assert_eq!(library.profiles.len(), 1);
    assert_eq!(std::fs::metadata(&at.path).unwrap().ino(), written);
    // A profile removed is dropped from it.
    std::fs::remove_file(profiles.path().join("a.lcp")).unwrap();
    assert!(Library::load(&stamp(&dirs), Some(&at)).profiles.is_empty());
    assert_ne!(std::fs::metadata(&at.path).unwrap().ino(), written);
    let index = std::fs::read_to_string(&at.path).unwrap();
    assert!(!index.contains("a.lcp"), "{index}");
}

/// A profile whose file name isn't UTF-8, which the index (JSON) can't
/// name, is still listed, parsed on each run, and the others are indexed.
#[cfg(target_os = "linux")]
#[test]
fn a_name_the_index_cant_hold_leaves_the_others_indexed() {
    use std::os::unix::ffi::OsStrExt;
    let profiles = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let odd = profiles
        .path()
        .join(std::ffi::OsStr::from_bytes(b"b\xff.lcp"));
    std::fs::write(&odd, test_profile("Testcam", "50mm F1.4", "B", 0., 0.)).unwrap();
    std::fs::write(
        profiles.path().join("a.lcp"),
        test_profile("Testcam", "35mm F2", "A", 0., 0.),
    )
    .unwrap();
    let dirs = [profiles.path().to_path_buf()];
    let at = at(cache.path(), "build");
    for _ in 0..2 {
        assert_eq!(Library::load(&stamp(&dirs), Some(&at)).profiles.len(), 2);
    }
    let index = std::fs::read_to_string(&at.path).expect("an index");
    assert!(index.contains("a.lcp"), "{index}");
}

/// A profile reads the same (`rawmakase fingerprint` hashes it) wherever its
/// folder is, read through the index or parsed whole, and before or after
/// its entries are read.
#[test]
fn a_profile_s_description_doesnt_depend_on_its_folder() {
    let text = test_profile("Testcam", "35mm F2", "A", -0.05, -0.5);
    let described = |dir: &Path| {
        std::fs::write(dir.join("a.lcp"), &text).unwrap();
        let cache = tempfile::tempdir().unwrap();
        let at = at(cache.path(), "b");
        // Made, then read back from the index.
        let _ = Library::load(&stamp(&[dir.to_path_buf()]), Some(&at));
        let library = Library::load(&stamp(&[dir.to_path_buf()]), Some(&at));
        let profile = &library.profiles[0];
        let before = format!("{profile:?}");
        assert!(profile.entries().is_some());
        assert_eq!(format!("{profile:?}"), before);
        before
    };
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = described(one.path());
    assert_eq!(a, described(two.path()));
    assert!(!a.contains(&*one.path().to_string_lossy()), "{a}");
    let parsed = Library::from_texts([("a.lcp", text.as_str())]);
    assert_eq!(format!("{:?}", parsed.profiles[0]), a);
}

/// Two sets of folders sharing one cache folder (the app's and a run with
/// another data folder) keep each other's profiles in the index; a folder
/// that is gone takes its own with it.
#[test]
fn folders_sharing_a_cache_keep_each_other_s_profiles() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let cache = tempfile::tempdir().unwrap();
    // Named apart, so the index is searched by name: JSON escapes a
    // Windows path's backslashes.
    for (dir, name, lens) in [
        (one.path(), "one.lcp", "35mm F2"),
        (two.path(), "two.lcp", "50mm F1.4"),
    ] {
        std::fs::write(dir.join(name), test_profile("Testcam", lens, "A", 0., 0.)).unwrap();
    }
    let at = at(cache.path(), "build");
    let load = |dir: &Path| Library::load(&stamp(&[dir.to_path_buf()]), Some(&at));
    let _ = load(one.path());
    let _ = load(two.path());
    let index = std::fs::read_to_string(&at.path).unwrap();
    for name in ["one.lcp", "two.lcp"] {
        assert!(index.contains(name), "{index}");
    }
    // The first folder's profile is read from the index, not its file.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let written = std::fs::metadata(&at.path).unwrap().ino();
        assert_eq!(load(one.path()).profiles.len(), 1);
        assert_eq!(
            std::fs::metadata(&at.path).unwrap().ino(),
            written,
            "made again"
        );
    }
    drop(two);
    // A profile added makes the index again, without the gone folder's.
    std::fs::write(
        one.path().join("b.lcp"),
        test_profile("Testcam", "85mm F1.8", "B", 0., 0.),
    )
    .unwrap();
    assert_eq!(load(one.path()).profiles.len(), 2);
    let index = std::fs::read_to_string(&at.path).unwrap();
    assert!(!index.contains("two.lcp"), "{index}");
}
