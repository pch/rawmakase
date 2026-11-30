//! `rawmakase merge-pano`: Photo Merge › Panorama without the desktop app.
//! It solves the panorama with `rawmakase_pano` and prints it: which photos
//! were taken from one place and which of them each place keeps, where each
//! place points, the lens, the projection and the canvas. Then, unless
//! `--solve-only`, it stitches the panorama into a DNG beside the first RAW
//! (`<name>-Pano.dng`, as Lightroom names it) or at `--output`, never over a
//! file. Nothing here reaches `app` (`scripts/deps-closures.txt`).
use crate::raw_defaults::DevelopDefaults;
use anyhow::{Context, Result, bail};
use rawmakase_cancel::Cancel;
use rawmakase_model::camera_data::Demosaic;
use rawmakase_pano::{Options, Projection, Solution, Stage, StitchOptions, StitchStage};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(clap::Args)]
pub struct MergePano {
    /// The panorama's RAWs, in the order they were taken. Bursts and the
    /// exposures of a bracket taken from one place are found and grouped.
    #[arg(required = true, num_args = 2..)]
    pub raws: Vec<PathBuf>,
    /// How to lay the panorama out; by default chosen by its field of view,
    /// as Lightroom's Auto Select Projection does.
    #[arg(long, value_enum)]
    pub projection: Option<ProjectionArg>,
    /// Solve the geometry and print it, writing nothing.
    #[arg(long)]
    pub solve_only: bool,
    /// Where to write the DNG, which must not exist. By default it goes
    /// beside the first RAW, named after it with -Pano.dng, or -Pano-2.dng
    /// and on when that is taken.
    #[arg(short, long, conflicts_with = "solve_only")]
    pub output: Option<PathBuf>,
    /// Stitch on the CPU, not the GPU.
    #[arg(long, conflicts_with = "solve_only")]
    pub cpu: bool,
    /// Add the DNG to this catalog, which must have the first RAW: the
    /// panorama starts from its edit there (white balance and profile), as
    /// merge-hdr's does, and its starting edit is its edit in the catalog.
    #[arg(long, conflicts_with = "solve_only")]
    pub catalog: Option<PathBuf>,
    /// Stack the DNG with its RAWs in the catalog, on top.
    #[arg(long, requires = "catalog")]
    pub stack: bool,
    /// An HDR panorama, as Lightroom's Photo Merge > HDR Panorama: each
    /// place's exposures are merged by Merge to HDR before the places are
    /// stitched, aligned by the panorama's own matches.
    #[arg(long)]
    pub hdr: bool,
}

/// The command line's names of [`Projection`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ProjectionArg {
    Spherical,
    Cylindrical,
    Perspective,
}

impl From<ProjectionArg> for Projection {
    fn from(p: ProjectionArg) -> Self {
        match p {
            ProjectionArg::Spherical => Self::Spherical,
            ProjectionArg::Cylindrical => Self::Cylindrical,
            ProjectionArg::Perspective => Self::Perspective,
        }
    }
}

/// Solves the panorama of `options.raws` and prints it to `out`, then,
/// unless `--solve-only`, stitches it and writes it with its starting edit
/// (the first RAW's, as Merge to HDR's starts from the active photo's, with
/// Auto Crop), its XMP and its preview; progress goes to `err`. The DNG's
/// path, when one was written.
pub fn merge_pano(
    options: &MergePano,
    libraries: &crate::libraries::Libraries,
    raw_defaults: &dyn Fn() -> DevelopDefaults,
    cancel: Cancel<'_>,
    out: &mut dyn Write,
    err: &mut (dyn Write + Send),
) -> Result<Option<PathBuf>> {
    let count = options.raws.len();
    // The catalog, its photos of the RAWs, and the edit of the first, which
    // the panorama starts from; checked before anything is stitched.
    let catalog = match &options.catalog {
        Some(path) if !options.solve_only => Some(crate::catalog_command::open_catalog(path, err)?),
        _ => None,
    };
    let sources: Vec<crate::catalog::PhotoId> = match &catalog {
        Some(c) if options.stack => options
            .raws
            .iter()
            .map(|raw| crate::catalog_command::photo_at(c, raw))
            .collect::<Result<_>>()?,
        Some(c) => vec![crate::catalog_command::photo_at(c, &options.raws[0])?],
        None => Vec::new(),
    };
    let record = match (&catalog, sources.first()) {
        (Some(c), Some(first)) => crate::catalog_command::photo_edit(c, *first)?,
        _ => crate::edits::EditRecord::default(),
    };
    let err = Mutex::new(err);
    let say = |line: String| {
        if let Ok(mut err) = err.lock() {
            let _ = writeln!(err, "{line}");
        }
    };
    let solve_line = move |stage: Stage| match stage {
        Stage::Decode(i) => format!("Reading {} of {count}", i + 1),
        Stage::Match => "Matching".to_owned(),
        Stage::Solve => "Solving".to_owned(),
    };
    let solve = Options {
        demosaic: Demosaic::Rawmakase,
        projection: options.projection.map(Projection::from),
        hdr: options.hdr,
    };
    if options.solve_only {
        let solution = rawmakase_pano::solve(
            &options.raws,
            &solve,
            &|stage| say(solve_line(stage)),
            cancel,
        )?;
        print(&solution, out)?;
        return Ok(None);
    }
    // Where the DNG may go: the name asked for, or the first free one of
    // `-Pano`, `-Pano-2`… beside the first RAW, chosen when it is put in place.
    let names = match &options.output {
        Some(path) => vec![path.clone()],
        None => beside(&options.raws[0]),
    };
    if let Some(path) = options.output.as_ref().filter(|p| p.exists()) {
        bail!("{} already exists", path.display());
    }
    let folder = names[0]
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf();
    // A folder that can't be written to (a missing one, a locked card) is
    // named now, not after minutes of solving and stitching.
    drop(
        crate::storage::staging_file(&folder)
            .with_context(|| format!("A panorama can't be written in {}", folder.display()))?,
    );
    // The RAWs as they are now: they are checked unchanged before the DNG
    // is put in place.
    let inputs: Vec<rawmakase_hdr_merge::FrameInput> = options
        .raws
        .iter()
        .map(|path| rawmakase_hdr_merge::FrameInput::read(path))
        .collect::<Result<_, _>>()?;
    let raw_defaults = raw_defaults();
    let active = crate::merge_hdr::ActiveEdit::resolve(
        &record,
        &options.raws[0],
        &raw_defaults,
        libraries,
        cancel,
    )?;
    for warning in &active.warnings {
        say(warning.clone());
    }
    let last = std::sync::atomic::AtomicU32::new(u32::MAX);
    let stitched = rawmakase_pano::stitch(
        &options.raws,
        &StitchOptions {
            solve,
            software: format!("RAWmakase {}", env!("CARGO_PKG_VERSION")),
            // Beside where the DNG goes: on its volume, and out of a
            // system temporary folder that may be in memory or shared.
            scratch: folder.clone(),
            gpu: (!options.cpu).then(|| crate::environment::gpu_options().clone()),
        },
        &|stage| match stage {
            StitchStage::Solve(stage) => say(solve_line(stage)),
            StitchStage::Decode(i) => say(format!("Decoding place {}", i + 1)),
            StitchStage::Render(done) => {
                let percent = (done * 100.) as u32 / 10 * 10;
                if last.swap(percent, std::sync::atomic::Ordering::Relaxed) != percent {
                    say(format!("Rendering {percent}%"));
                }
            }
            StitchStage::Write => say("Writing".to_owned()),
        },
        cancel,
    )?;
    for note in &stitched.notes {
        say(note.clone());
    }
    let published = publish(
        &stitched,
        &inputs,
        active.active(),
        &raw_defaults,
        libraries,
        &folder,
        &names,
        cancel,
    )?;
    let output = published.path.clone();
    for note in &published.notes {
        say(note.clone());
    }
    if let Some(mut catalog) = catalog {
        for note in crate::merge_command::add(
            &mut catalog,
            &published,
            options.stack.then_some(&sources[..]),
        )? {
            say(note);
        }
    }
    print(&stitched.solution, out)?;
    if let Some([l, t, r, b]) = stitched.crop {
        writeln!(
            out,
            "Auto Crop {:.1}% × {:.1}% of the canvas",
            (r - l) * 100.,
            (b - t) * 100.
        )?;
    }
    let [w, h] = stitched.size;
    writeln!(
        out,
        "Wrote {} ({w} × {h}) on the {}",
        output.display(),
        stitched.renderer
    )?;
    Ok(Some(output))
}

/// Puts `stitched` in place, as the first of `names` that is free (all in
/// `folder`), with its starting edit, XMP and preview, as Merge to HDR's
/// publish does. The edit and preview are worked out from a small DNG of the
/// same photo ([`rawmakase_pano::Stitched::small`] under the same facts),
/// staged beside it and opened as the photo it will be, for its camera, raw
/// defaults and the preview's render: opening the whole canvas would decode
/// it whole. The DNG is staged in `folder`, synced, the RAWs `inputs` checked
/// unchanged and `cancel` checked, then renamed into place without replacing
/// a file: nothing is published after a cancel, a changed RAW or a failure.
#[allow(clippy::too_many_arguments)]
fn publish(
    stitched: &rawmakase_pano::Stitched,
    inputs: &[rawmakase_hdr_merge::FrameInput],
    active: crate::merge_hdr::Active<'_>,
    raw_defaults: &DevelopDefaults,
    libraries: &crate::libraries::Libraries,
    folder: &std::path::Path,
    names: &[PathBuf],
    cancel: Cancel<'_>,
) -> Result<crate::merge_hdr::Published> {
    let provisional = crate::storage::staging_file(folder)?;
    {
        let small = &stitched.small;
        let bytes = rawmakase_hdr_merge::encode(
            &rawmakase_hdr_merge::LinearImage {
                width: small.width,
                height: small.height,
                pixels: &small.pixels,
                coverage: None,
            },
            &stitched.facts,
            cancel,
        )?;
        let mut file = std::io::BufWriter::new(provisional.as_file());
        file.write_all(&bytes)?;
        file.flush()?;
    }
    let path = provisional.path();
    let raw =
        crate::photo::open(path, &libraries.lenses).context("The stitched DNG can't be read")?;
    let m = raw.metadata.clone();
    let profiles = crate::camera_look::with_default(
        path,
        &libraries.lenses,
        &libraries.fits,
        &m,
        libraries.profiles.installed(&m).0,
        cancel,
    );
    let defaults = crate::edits::resolve(
        &crate::edits::EditRecord::default(),
        path,
        &m,
        &profiles,
        raw_defaults,
    )?
    .recipe;
    let (recipe, notes) = starting_edit(
        &defaults,
        active,
        &m,
        &profiles,
        stitched.crop,
        &libraries.lensfun,
    );
    recipe.validate()?;
    let captured = crate::photo::camera_exif(path).and_then(|e| e.captured());
    let preview = crate::merge_hdr::preview(raw, &recipe, cancel)?;
    drop(provisional);
    let rendered = crate::time::now_xmp();
    let name = |p: &std::path::Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let reference = name(&inputs[stitched.reference].path);
    for path in names {
        if path.exists() {
            continue;
        }
        let xmp = crate::xmp::write::merged_dng_packet(
            &recipe,
            &m,
            &crate::xmp::write::MergedDng {
                kind: crate::xmp::write::MergeKind::Panorama,
                creator_tool: format!("RAWmakase {}", env!("CARGO_PKG_VERSION")),
                name: name(path),
                reference: reference.clone(),
                captured: captured.clone(),
                now: rendered.clone(),
            },
        );
        let extras = rawmakase_hdr_merge::Extras {
            xmp: Some(&xmp),
            preview: preview
                .as_ref()
                .map(|(jpeg, width, height)| rawmakase_hdr_merge::Preview {
                    jpeg,
                    width: *width,
                    height: *height,
                    application: ("RAWmakase", env!("CARGO_PKG_VERSION")),
                    rendered: &rendered,
                }),
        };
        let not_written = || format!("The panorama couldn't be saved in {}", folder.display());
        let mut staged = crate::storage::staging_file(folder).with_context(not_written)?;
        {
            let mut file = std::io::BufWriter::with_capacity(1 << 20, staged.as_file_mut());
            stitched
                .dng
                .with(&extras)?
                .write_to(&mut file)
                .and_then(|()| file.flush())
                .with_context(not_written)?;
        }
        staged.as_file().sync_all().with_context(not_written)?;
        for input in inputs {
            if crate::storage::Identity::read(&input.path).ok().as_ref() != Some(&input.identity) {
                bail!(
                    "{} changed while it was being stitched; nothing was saved",
                    name(&input.path)
                );
            }
        }
        if cancel.is_cancelled() {
            return Err(rawmakase_pano::Error::Cancelled.into());
        }
        match crate::storage::persist_noclobber(staged, path) {
            Ok(_) => {
                // In place: a folder that can't be synced leaves only its
                // durability across a crash in doubt.
                let _ = crate::storage::sync_dir(folder);
                return Ok(crate::merge_hdr::Published {
                    path: path.clone(),
                    recipe,
                    notes,
                });
            }
            // Taken since it was found free: the next name.
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(anyhow::Error::from(e.error).context(not_written())),
        }
    }
    match names {
        [only] => bail!("{} already exists", only.display()),
        _ => bail!("No free name for the panorama in {}", folder.display()),
    }
}

/// The panorama's starting edit: `defaults` (its raw defaults) with the
/// active photo's white balance and profile, `crop` (Auto Crop) and High
/// Dynamic Range off, as Merge to HDR's, but with lens profile corrections
/// off whatever the defaults say: the stitch undid the distortion, and a
/// profile's vignetting is a single frame's, not the panorama's.
fn starting_edit(
    defaults: &crate::model::recipe::Recipe,
    active: crate::merge_hdr::Active<'_>,
    m: &crate::camera_data::Metadata,
    profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    crop: Option<[f32; 4]>,
    lensfun: &crate::lens::lensfun::installed::Handle,
) -> (crate::model::recipe::Recipe, Vec<String>) {
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let mut groups = GroupSelection::none();
    for group in [
        SettingGroup::WhiteBalance,
        SettingGroup::TreatmentAndProfile,
    ] {
        groups.set(group, GroupInclusion::Included);
    }
    let (mut recipe, notes) =
        crate::merge_hdr::starting_edit_with(&groups, defaults, active, m, profiles, crop, lensfun);
    recipe.lens_profile = false;
    (recipe, notes)
}

/// The names a panorama of `first` may take beside it, in order:
/// `<name>-Pano.dng`, then `-Pano-2.dng` and on, as Lightroom names its
/// panoramas.
fn beside(first: &std::path::Path) -> Vec<PathBuf> {
    let stem = first
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Panorama".into());
    let dir = first.parent().unwrap_or(std::path::Path::new("."));
    (1..1000)
        .map(|n| {
            dir.join(if n == 1 {
                format!("{stem}-Pano.dng")
            } else {
                format!("{stem}-Pano-{n}.dng")
            })
        })
        .collect()
}

/// The solution as text: one line per camera position, then the panorama.
fn print(s: &Solution, out: &mut dyn Write) -> Result<()> {
    writeln!(
        out,
        "{} photos, {} positions",
        s.shots.len(),
        s.positions.len()
    )?;
    for (i, p) in s.positions.iter().enumerate() {
        let shots: Vec<String> = p
            .shots
            .iter()
            .map(|&j| {
                let shot = &s.shots[j];
                let mark = if j == p.reference {
                    "*"
                } else if shot.kept {
                    "+"
                } else {
                    ""
                };
                format!("{}{mark} ({:+.1} EV)", shot.name, shot.ev)
            })
            .collect();
        writeln!(
            out,
            "  {:>2}: yaw {:+7.2}°  pitch {:+6.2}°  roll {:+5.2}°  gain {:+5.2} EV  {}",
            i + 1,
            p.yaw,
            p.pitch,
            p.roll,
            p.gain.log2(),
            shots.join(", ")
        )?;
    }
    writeln!(out, "  (* solved with, + kept for its exposure)")?;
    writeln!(
        out,
        "Focal length {:.0} px{}, distortion k0 {:+.4} k1 {:+.4}",
        s.focal,
        if s.focal_from_exif {
            " (from the EXIF)"
        } else {
            ""
        },
        s.distortion[0],
        s.distortion[1],
    )?;
    writeln!(
        out,
        "Residual {:.2} px median, {:.2} px RMS",
        s.median, s.rms
    )?;
    if let Some((error, a, b)) = &s.worst {
        writeln!(out, "Worst pair {a} – {b}: {error:.2} px median")?;
    }
    let [lon, lat] = s.extent;
    writeln!(
        out,
        "Field {:.1}° × {:.1}°, {} projection",
        lon[1] - lon[0],
        lat[1] - lat[0],
        s.projection.name()
    )?;
    let [w, h] = s.canvas;
    writeln!(
        out,
        "Canvas {w} × {h} px ({:.0} MP) before cropping",
        (w * h) as f64 / 1e6
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;

    /// A photo that can't be read is named, and nothing is printed.
    #[test]
    fn a_photo_that_cant_be_read_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let raws: Vec<PathBuf> = ["A.CR3", "B.CR3"]
            .iter()
            .map(|name| {
                let path = dir.path().join(name);
                std::fs::write(&path, b"not a raw").unwrap();
                path
            })
            .collect();
        let options = MergePano {
            raws,
            projection: None,
            solve_only: true,
            output: None,
            cpu: false,
            catalog: None,
            stack: false,
            hdr: false,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let e = merge_pano(
            &options,
            &crate::libraries::Libraries::default(),
            &Default::default,
            Cancel::NEVER,
            &mut out,
            &mut err,
        )
        .unwrap_err();
        assert!(e.to_string().contains("A.CR3"), "{e}");
        assert!(out.is_empty());
    }

    /// A folder the DNG can't go in is refused before any photo is read:
    /// these aren't RAWs, so a stitch would have failed on them instead.
    #[test]
    fn an_unwritable_folder_is_refused_before_the_stitch() {
        let dir = tempfile::tempdir().unwrap();
        let raws: Vec<PathBuf> = ["A.CR3", "B.CR3"]
            .iter()
            .map(|name| {
                let path = dir.path().join(name);
                std::fs::write(&path, b"not a raw").unwrap();
                path
            })
            .collect();
        let options = MergePano {
            raws,
            projection: None,
            solve_only: false,
            output: Some(dir.path().join("missing").join("Pano.dng")),
            cpu: true,
            catalog: None,
            stack: false,
            hdr: false,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let e = merge_pano(
            &options,
            &crate::libraries::Libraries::default(),
            &Default::default,
            Cancel::NEVER,
            &mut out,
            &mut err,
        )
        .unwrap_err();
        assert!(e.to_string().contains("can't be written in"), "{e}");
        assert!(e.to_string().contains("missing"), "{e}");
    }

    /// Raw defaults that turn lens profile corrections on don't turn them on
    /// in a panorama's starting edit: its distortion is undone already.
    #[test]
    fn a_panoramas_edit_leaves_lens_profiles_off() {
        let (recipe, m) = crate::merge_hdr::tests::active();
        let defaults = crate::model::recipe::Recipe {
            lens_profile: true,
            ..Default::default()
        };
        let (edit, _) = starting_edit(
            &defaults,
            crate::merge_hdr::Active {
                recipe: &recipe,
                metadata: &m,
            },
            &m,
            &[],
            Some([0.1, 0.2, 0.9, 0.8]),
            &crate::lens::lensfun::installed::Handle::none(),
        );
        assert!(!edit.lens_profile);
        assert!(!edit.hdr.enabled);
        assert_eq!(edit.temperature, recipe.temperature);
    }

    /// A panorama of real RAWs, which can't be committed: set
    /// `RAWMAKASE_PANORAMA` to a folder of one (as many photos as it holds,
    /// in name order) and run with `--ignored`. With `--catalog --stack`
    /// the DNG is added on top of a stack of its RAWs, its starting edit
    /// (with Auto Crop) its catalog edit.
    #[test]
    #[ignore = "needs a folder of real panorama RAWs"]
    fn a_panorama_is_added_and_stacked() {
        let Ok(folder) = std::env::var("RAWMAKASE_PANORAMA") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos).unwrap();
        let mut raws: Vec<PathBuf> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| crate::storage::is_raw(p))
            .collect();
        raws.sort();
        let raws: Vec<PathBuf> = raws
            .iter()
            .map(|p| {
                let copy = photos.join(p.file_name().unwrap());
                std::fs::hard_link(p, &copy)
                    .or_else(|_| std::fs::copy(p, &copy).map(drop))
                    .unwrap();
                copy
            })
            .collect();
        let catalog_path = dir.path().join("Photos.rawmakase");
        let mut catalog = Catalog::create(&catalog_path).unwrap();
        catalog.add_folder(&photos).unwrap();
        drop(catalog);
        let options = MergePano {
            raws: raws.clone(),
            projection: None,
            solve_only: false,
            output: None,
            cpu: false,
            catalog: Some(catalog_path.clone()),
            stack: true,
            hdr: true,
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let written = merge_pano(
            &options,
            &crate::libraries::Libraries::default(),
            &Default::default,
            Cancel::NEVER,
            &mut out,
            &mut err,
        )
        .unwrap()
        .unwrap();
        let catalog = Catalog::open(&catalog_path).unwrap();
        let photo = crate::catalog_command::photo_at(&catalog, &written).unwrap();
        let edit = catalog.load_edit(photo, &written).unwrap().unwrap();
        // Auto Crop is its edit's crop: something cut on some side.
        assert_ne!(
            edit.recipe.crop,
            [0., 0., 1., 1.],
            "{}",
            String::from_utf8_lossy(&out)
        );
        assert!(!edit.recipe.lens_profile);
        let stack = catalog.stack_of(photo).unwrap();
        assert_eq!(stack.first(), Some(&photo));
        assert_eq!(stack.len(), raws.len() + 1);
    }
}
