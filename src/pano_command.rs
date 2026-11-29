//! `rawmakase merge-pano`: Photo Merge › Panorama's geometry without the
//! desktop app. It solves the panorama with `rawmakase_pano` and prints it:
//! which photos were taken from one place and which of them each place keeps,
//! where each place points, its exposure gain, the lens, the projection and
//! the canvas. It writes nothing. Nothing here reaches `app`
//! (`scripts/deps-closures.txt`).
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rawmakase_model::camera_data::Demosaic;
use rawmakase_pano::{Options, Projection, Solution, Stage};
use std::io::Write;
use std::path::PathBuf;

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

/// Solves the panorama of `options.raws` and prints it to `out`; progress
/// goes to `err`.
pub fn merge_pano(
    options: &MergePano,
    cancel: Cancel<'_>,
    out: &mut dyn Write,
    err: &mut (dyn Write + Send),
) -> Result<()> {
    let count = options.raws.len();
    let err = std::sync::Mutex::new(err);
    let solution = rawmakase_pano::solve(
        &options.raws,
        &Options {
            demosaic: Demosaic::Rawmakase,
            projection: options.projection.map(Projection::from),
        },
        &|stage| {
            let line = match stage {
                Stage::Decode(i) => format!("Reading {} of {count}", i + 1),
                Stage::Match => "Matching".to_owned(),
                Stage::Solve => "Solving".to_owned(),
            };
            if let Ok(mut err) = err.lock() {
                let _ = writeln!(err, "{line}");
            }
        },
        cancel,
    )?;
    print(&solution, out)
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
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let e = merge_pano(&options, Cancel::NEVER, &mut out, &mut err).unwrap_err();
        assert!(e.to_string().contains("A.CR3"), "{e}");
        assert!(out.is_empty());
    }
}
