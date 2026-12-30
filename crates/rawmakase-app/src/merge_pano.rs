//! Photo Merge › Panorama's publishing, for the command line and the
//! Library alike: the photos read and solved, then stitched by
//! `rawmakase_pano` and the DNG put in place with its starting edit, XMP and
//! preview, as [`crate::merge_hdr`] publishes Merge to HDR's. `rawmakase
//! merge-pano` (`pano_command`) and the app's Merge to Panorama window both
//! call it. It never reaches `app` (`scripts/deps-closures.txt`).
use crate::merge_hdr::{Active, Published};
use crate::raw_defaults::DevelopDefaults;
use anyhow::{Context, Result, bail};
use rawmakase_cancel::Cancel;
use rawmakase_hdr_merge::FrameInput;
use rawmakase_pano::{Options, Solution, Stage, StitchOptions, StitchStage};
use std::io::Write;
use std::path::{Path, PathBuf};

/// A panorama solved, with its photos as they were read: they are checked
/// unchanged before its DNG is put in place.
pub struct Solved {
    pub inputs: Vec<FrameInput>,
    pub solution: Solution,
}

/// Reads the photos at `raws` (their identities first, then their pixels)
/// and solves their panorama.
pub fn solve(
    raws: &[PathBuf],
    options: &Options,
    progress: &(dyn Fn(Stage) + Sync),
    cancel: Cancel<'_>,
) -> Result<Solved> {
    let inputs: Vec<FrameInput> = raws
        .iter()
        .map(|path| FrameInput::read(path))
        .collect::<Result<_, _>>()?;
    let solution = rawmakase_pano::solve(raws, options, progress, cancel)?;
    Ok(Solved { inputs, solution })
}

/// What stitching told besides the DNG.
pub struct Stitch {
    pub solution: Solution,
    pub size: [u32; 2],
    /// What rendered it: the GPU's name, or the CPU and why.
    pub renderer: String,
    pub crop: Option<[f32; 4]>,
}

/// Stitches `solved` (the photos at `raws`, perhaps reprojected) with
/// `solve`'s options, on the GPU `gpu` opens or the CPU, and publishes it as
/// the first free name of `names` (all in one folder), starting from
/// `active`'s edit, with Auto Crop as its crop when `auto_crop`. What the
/// stitch has to say goes to `note` before the DNG is published, so it is
/// told even when publishing fails. The scratch store goes in that folder, on the DNG's
/// volume and out of a system temporary folder that may be in memory or
/// shared.
#[allow(clippy::too_many_arguments)]
pub fn stitch_and_publish(
    raws: &[PathBuf],
    solved: Solved,
    solve: &Options,
    gpu: Option<crate::develop::gpu::Options>,
    auto_crop: bool,
    active: Active<'_>,
    raw_defaults: &DevelopDefaults,
    libraries: &crate::libraries::Libraries,
    names: &[PathBuf],
    progress: &(dyn Fn(StitchStage) + Sync),
    note: &dyn Fn(String),
    cancel: Cancel<'_>,
) -> Result<(Stitch, Published)> {
    let folder = folder_of(names);
    let Solved { inputs, solution } = solved;
    let stitched = rawmakase_pano::stitch_solved(
        raws,
        solution,
        &StitchOptions {
            solve: solve.clone(),
            software: format!("RAWmakase {}", crate::build_info::VERSION),
            scratch: folder.clone(),
            gpu,
        },
        progress,
        cancel,
    )?;
    for line in &stitched.notes {
        note(line.clone());
    }
    let published = publish(
        &stitched,
        stitched.crop.filter(|_| auto_crop),
        &inputs,
        active,
        raw_defaults,
        libraries,
        &folder,
        names,
        cancel,
    )?;
    let rawmakase_pano::Stitched {
        solution,
        size,
        renderer,
        crop,
        ..
    } = stitched;
    Ok((
        Stitch {
            solution,
            size,
            renderer,
            crop,
        },
        published,
    ))
}

/// The folder `names` are in; the working folder for a bare name.
pub fn folder_of(names: &[PathBuf]) -> PathBuf {
    names
        .first()
        .and_then(|n| n.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

/// Puts `stitched` in place, as the first of `names` that is free (all in
/// `folder`), with its starting edit (`crop` its crop), XMP and preview, as
/// Merge to HDR's publish does. The edit and preview are worked out from a
/// small DNG of the same photo ([`rawmakase_pano::Stitched::small`] under
/// the same facts), staged beside it and opened as the photo it will be, for
/// its camera, raw defaults and the preview's render: opening the whole
/// canvas would decode it whole. The DNG is staged in `folder`, synced, the RAWs `inputs` checked
/// unchanged and `cancel` checked, then renamed into place without replacing
/// a file: nothing is published after a cancel, a changed RAW or a failure.
#[allow(clippy::too_many_arguments)]
fn publish(
    stitched: &rawmakase_pano::Stitched,
    crop: Option<[f32; 4]>,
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
    let (recipe, notes) = starting_edit(&defaults, active, &m, &profiles, crop, &libraries.lensfun);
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
                creator_tool: format!("RAWmakase {}", crate::build_info::VERSION),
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
                    application: ("RAWmakase", crate::build_info::VERSION),
                    rendered: &rendered,
                }),
        };
        let not_written = || format!("The panorama couldn't be saved in {}", folder.display());
        let staged = stage_and_sync(folder, |file| {
            let mut file = std::io::BufWriter::with_capacity(1 << 20, file);
            stitched
                .dng
                .with(&extras)?
                .write_to(&mut file)
                .and_then(|()| file.flush())
                .with_context(not_written)
        })?;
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

/// Stages a panorama DNG in `folder` and syncs it durably before publish.
fn stage_and_sync(
    folder: &std::path::Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<()>,
) -> Result<tempfile::NamedTempFile> {
    let not_written = || format!("The panorama couldn't be saved in {}", folder.display());
    let mut staged = crate::storage::staging_file(folder).with_context(not_written)?;
    write(staged.as_file_mut())?;
    crate::storage::sync_file(staged.as_file()).with_context(not_written)?;
    Ok(staged)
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
pub fn beside(first: &std::path::Path) -> Vec<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[cfg(target_vendor = "apple")]
    #[test]
    fn panorama_staging_handles_macos_smb_enotsup_and_cleans_up_on_sync_error() {
        use crate::storage::sync_faults::{SyncFault, with_sync_fault};

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("IMG_1-Pano.dng");

        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::ENOTSUP),
                plain_errno: None,
            },
            || -> Result<()> {
                let staged =
                    stage_and_sync(dir.path(), |f| Ok(std::io::Write::write_all(f, b"dng")?))?;
                crate::storage::persist_noclobber(staged, &target)
                    .map_err(|e| anyhow::Error::from(e.error))?;
                crate::storage::sync_dir(dir.path())?;
                Ok(())
            },
        );
        res.unwrap();
        assert!(calls.full >= 2 && calls.plain == calls.full, "{calls:?}");
        assert_eq!(std::fs::read(&target).unwrap(), b"dng");
        let partials: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".partial"))
            .collect();
        assert!(partials.is_empty(), "{partials:?}");

        let (res, calls) = with_sync_fault(
            SyncFault {
                full_errno: Some(libc::EIO),
                plain_errno: None,
            },
            || stage_and_sync(dir.path(), |f| Ok(std::io::Write::write_all(f, b"dng2")?)),
        );
        assert!(res.is_err());
        assert_eq!(calls.full, 1);
        assert_eq!(calls.plain, 0);
        let partials: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".partial"))
            .collect();
        assert!(partials.is_empty(), "{partials:?}");
    }
}
