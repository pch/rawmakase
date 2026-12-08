//! What the app's tests share: editors with a catalog or a photo, frames run
//! through them, and the clicks and keys they send.
use crate::app::*;
use crate::camera_data::{CameraImage, Metadata};
use crate::catalog::PhotoId;
use eframe::egui::{Pos2, Rect};
use std::sync::Arc;

/// Delivers worker events until no catalog work is under way.
pub(in crate::app) fn settle_catalog(editor: &mut Editor, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.activity.is_busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
        editor.events(ctx);
    }
    assert!(
        !editor.core.activity.is_busy(),
        "the catalog work never finished"
    );
}

/// An editor with a catalog of `names`, its Library open.
pub(in crate::app) fn editor_with_catalog(
    names: &[&str],
) -> anyhow::Result<(tempfile::TempDir, Editor, Vec<PhotoId>)> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    for name in names {
        std::fs::write(photos.join(name), b"fixture")?;
    }
    let path = d.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let library = crate::app::library::Library::load(&path, ctx)?;
    let ids = library.session.photos().iter().map(|p| p.id).collect();
    e.set_library(library);
    e.core.module = Module::Library;
    Ok((d, e, ids))
}

pub(in crate::app) fn press(e: &mut Editor, key: egui::Key, modifiers: egui::Modifiers) {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            // Pressed and released, as a real key is, so the next press of
            // the same key is not a repeat.
            events: [true, false]
                .map(|pressed| egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .into(),
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
}

/// A small photo of colors spread along blue, with its metadata; decoded unless
/// `decoded` is false.
pub(in crate::app) fn editor_with_blue_photo(
    ctx: &egui::Context,
    session: crate::app::preferences::session::Session,
    decoded: bool,
) -> (Editor, Arc<CameraImage>) {
    let mut editor = Editor::with_context(ctx, None, session, None);
    editor.core.module = Module::Develop;
    let image = blue_image();
    editor.core.document.metadata = Some(image.metadata.clone());
    if decoded {
        editor.core.document.set_image(image.clone());
    }
    (editor, image)
}

/// The small photo of colors spread along blue that [`editor_with_blue_photo`] opens.
pub(in crate::app) fn blue_image() -> Arc<CameraImage> {
    let (width, height) = (32u32, 24u32);
    let metadata = Metadata {
        width,
        height,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    Arc::new(CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: (0..width * height)
            .map(|i| {
                let v = 0.05 + 0.3 * (i % width) as f32 / width as f32;
                [v, v, 2. * v]
            })
            .collect(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    })
}

/// Runs `action` with the same pre/post Develop view hooks as a frame (aspect
/// read, hover clears, view reconciliation), without an outer edit frame.
pub(in crate::app) fn in_edit_frame(
    _ctx: &egui::Context,
    editor: &mut Editor,
    action: impl FnOnce(&mut Editor),
) {
    editor.ensure_aspect_read();
    action(editor);
    editor.reconcile_view();
}

/// A catalog of two photos, A and B, the latter rated 2, in an editor.
pub(in crate::app) fn two_photo_editor()
-> anyhow::Result<(tempfile::TempDir, egui::Context, Editor, [PhotoId; 2])> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"identity fixture a")?;
    std::fs::write(photos.join("b.ARW"), b"identity fixture b")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut l = library::Library::load(&catalog, ctx.clone())?;
    let id = |name: &str, l: &library::Library| {
        l.session
            .photos()
            .iter()
            .find(|p| p.filename.ends_with(name))
            .unwrap()
            .id
    };
    let (a, b) = (id("a.ARW", &l), id("b.ARW", &l));
    l.edit_metadata(
        b,
        crate::app::library::photo_metadata::Edit::Rating(2),
        false,
    )?;
    l.take_done();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    editor.core.module = Module::Library;
    Ok((dir, ctx, editor, [a, b]))
}

pub(in crate::app) fn rating(editor: &Editor, id: PhotoId) -> i32 {
    editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(id)
        .unwrap()
        .rating
}

/// A frame of the whole window, with a button holding the keyboard focus when
/// `focus` says so.
pub(in crate::app) fn panel_frame(e: &mut Editor, events: Vec<egui::Event>, focus: FocusedButton) {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            events,
            ..Default::default()
        },
        |ui| {
            if focus == FocusedButton::Yes {
                egui::Area::new(egui::Id::new("focus-holder"))
                    .show(ui.ctx(), |ui| ui.button("focused").request_focus());
            }
            e.draw(ui)
        },
    );
    output.textures_delta.clear();
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum FocusedButton {
    Yes,
    No,
}

pub(in crate::app) fn key_down(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }]
}

/// The accessibility tree of `editor`'s Develop controls in a frame given `events`.
pub(in crate::app) fn controls_frame(
    ctx: &egui::Context,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(320., 1600.))),
            events,
            ..Default::default()
        },
        |ui| {
            editor.ensure_aspect_read();
            egui::CentralPanel::default().show(ui, |ui| editor.controls(ui));
            editor.reconcile_view();
        },
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

pub(in crate::app) fn press_and_release(at: Pos2) -> [Vec<egui::Event>; 2] {
    [true, false].map(|pressed| {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    })
}

pub(in crate::app) fn centre(node: &egui::accesskit::Node) -> Pos2 {
    let b = node.bounds().expect("placed");
    Pos2::new(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32)
}

/// A Develop panel for a photo of `model`, with Adobe's installation scanned as
/// holding nothing, so the panel never depends on what this machine has installed.
pub(in crate::app) fn community_editor(ctx: &egui::Context, model: &str, rendered: bool) -> Editor {
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut editor = Editor::with_context(ctx, None, Default::default(), None);
    editor.core.document.metadata = Some(Metadata {
        make: "Fujifilm".into(),
        model: model.into(),
        source: if rendered {
            crate::camera_data::Source::Rendered
        } else {
            Default::default()
        },
        ..Default::default()
    });
    editor
        .core
        .adobe_profiles_mut()
        .insert(("Fujifilm".into(), model.into()), Vec::new());
    // Nor on the profile library's files.
    editor.assume_catalogue_profiles_available();
    editor
}

pub(in crate::app) fn labelled<'a>(
    tree: &'a egui::accesskit::TreeUpdate,
    label: &str,
) -> Option<&'a egui::accesskit::Node> {
    tree.nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label() == Some(label) || n.value() == Some(label))
}

pub(in crate::app) fn click(
    ctx: &egui::Context,
    editor: &mut Editor,
    node: &egui::accesskit::Node,
) {
    let [down, up] = press_and_release(centre(node));
    controls_frame(ctx, editor, down);
    controls_frame(ctx, editor, up);
}

/// A program of the workspace (`name`, without the platform's suffix), as
/// `cargo build -p <package>` leaves it: in the profile's folder (`target/debug`),
/// found among the folders above this test binary. Cargo keeps unit test binaries
/// at different depths below that folder (`deps/` until 1.99, `build/<package>/<hash>/out/`
/// from 1.100) and gives unit tests no variable naming it, so the nearest folder
/// above that holds the program is taken. `None` until it is built.
pub(in crate::app) fn built_program(name: &str) -> Option<std::path::PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
}

/// A scan of a black & white negative as a 16-bit PNG: the negative of a ramp from
/// `thin` to `dense` density above a clear film base, or one value throughout (a
/// flat frame, which the Negative panel's Auto can't level) when the two are equal.
pub(in crate::app) use crate::app::library::sync::{
    negative_scan_png, save_conversion, synced_conversion,
};

/// [`negative_scan_png`]'s negative as a scan SilverFast declares linear: a 16-bit RGB
/// TIFF without a profile holding the film's transmitted light as linear samples, with
/// SilverFast's `Software` and XMP declaration (`raster::linear_scan`).
pub(in crate::app) fn linear_scan_tif(
    path: &std::path::Path,
    thin: f32,
    dense: f32,
) -> anyhow::Result<()> {
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;
    let (width, height) = (96u32, 64u32);
    let samples: Vec<u16> = (0..width * height)
        .flat_map(|i| {
            let (x, y) = (i % width, i / width);
            let t = 0.8 * x as f32 / 95. + 0.2 * y as f32 / 63.;
            let v = 0.85 * 10f32.powf(-(thin + (dense - thin) * t));
            [1., 0.7, 0.45].map(|tint: f32| (65535. * v * tint) as u16)
        })
        .collect();
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:Silverfast="LSI/" Silverfast:HDRScan="Yes" Silverfast:Gamma="1" Silverfast:GammaMakernotes="1" Silverfast:Negative="Yes"/></rdf:RDF></x:xmpmeta>"#;
    let mut tiff = TiffEncoder::new(std::fs::File::create(path)?)?;
    let mut image = tiff.new_image::<colortype::RGB16>(width, height)?;
    image
        .encoder()
        .write_tag(Tag::Software, "SilverFast 9.2.9")?;
    image
        .encoder()
        .write_tag(Tag::Unknown(700), xmp.as_bytes())?;
    image.write_data(&samples)?;
    Ok(())
}

/// What in `tree`, drawn in a column `width` wide from x = 0, reaches past the
/// column's right edge or overlaps another control or caption: one line each,
/// naming them. Only what someone reads or presses counts, not the containers
/// around it.
pub(in crate::app) fn crowded_controls(
    tree: &egui::accesskit::TreeUpdate,
    width: f32,
) -> Vec<String> {
    use egui::accesskit::Role;
    let nodes: Vec<_> = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .filter(|n| {
            matches!(
                n.role(),
                Role::Button
                    | Role::DefaultButton
                    | Role::CheckBox
                    | Role::Switch
                    | Role::ComboBox
                    | Role::Label
                    | Role::SpinButton
                    | Role::Slider
                    | Role::TextInput
                    | Role::RadioButton
            )
        })
        .filter_map(|n| {
            let b = n.bounds()?;
            let text = n.label().or(n.value()).unwrap_or_default().to_owned();
            (b.width() > 0. && b.height() > 0.).then_some((text, n.role(), b))
        })
        .collect();
    let mut crowded = Vec::new();
    for (i, (text, role, b)) in nodes.iter().enumerate() {
        if b.x1 > f64::from(width) + 0.5 {
            crowded.push(format!(
                "{role:?} {text:?} reaches {:.1} pt in a {width} pt column",
                b.x1
            ));
        }
        for (other, other_role, o) in &nodes[i + 1..] {
            // A label that wraps in a run of text spans the run's lines, so
            // it overlaps its neighbours' bounds though not their words.
            if *role == Role::Label && *other_role == Role::Label {
                continue;
            }
            let overlap = b.intersect(*o);
            if overlap.width() > 0.5 && overlap.height() > 0.5 {
                crowded.push(format!(
                    "{role:?} {text:?} overlaps {other_role:?} {other:?}"
                ));
            }
        }
    }
    crowded
}
