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
use rawmakase_pano::{Options, Projection, Solution, Stage, StitchStage};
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
        None => crate::merge_pano::beside(&options.raws[0]),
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
    let solved = crate::merge_pano::solve(
        &options.raws,
        &solve,
        &|stage| say(solve_line(stage)),
        cancel,
    )?;
    let last = std::sync::atomic::AtomicU32::new(u32::MAX);
    let (stitched, published) = crate::merge_pano::stitch_and_publish(
        &options.raws,
        solved,
        &solve,
        (!options.cpu).then(|| crate::environment::gpu_options().clone()),
        true,
        active.active(),
        &raw_defaults,
        libraries,
        &names,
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
        &say,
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
