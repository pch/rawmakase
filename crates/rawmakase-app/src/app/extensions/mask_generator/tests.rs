//! The checks on either side of a mask request that need no program: the
//! coverage copied out, the image's key and the saved input identity, and
//! what errors mean to the drawer. The requests themselves run end to end in
//! `subject_mask::extension_tests`.
use super::*;
use rawmakase_extensions::protocol::viewer::Click;

#[test]
fn coverage_of_the_wrong_size_or_too_large_is_refused() {
    let bytes = vec![7u8; 12];
    assert_eq!(copy_out(Some(&bytes), 4, 3), Ok(bytes.clone()));
    // A larger mapping holds the coverage at its start.
    assert_eq!(copy_out(Some(&[1; 20]), 4, 3), Ok(vec![1; 12]));
    let short = copy_out(Some(&bytes[..11]), 4, 3);
    assert!(matches!(short, Err(Failure::Failed(why)) if why.contains("11 bytes")));
    assert!(matches!(copy_out(None, 4, 3), Err(Failure::Failed(_))));
    for (w, h) in [(MAX_SIDE + 1, 1), (1, MAX_SIDE + 1), (0, 3)] {
        assert!(
            matches!(copy_out(Some(&bytes), w, h), Err(Failure::Failed(_))),
            "{w}x{h}"
        );
    }
}

#[test]
fn all_zero_coverage_is_the_failure_it_stands_for() {
    let source = BitmapSource {
        feature: "dev.x/y".into(),
        model: "m@1".into(),
        input: "i".into(),
    };
    assert_eq!(
        keep(2, 1, vec![0, 0], Failure::NothingFound, source.clone()).err(),
        Some(Failure::NothingFound)
    );
    let kept = keep(2, 1, vec![0, 9], Failure::NothingFound, source).unwrap();
    assert_eq!((kept.width, kept.height), (2, 1));
}

#[test]
fn the_image_key_names_the_size_and_the_pixels() {
    let key = image_key(2, 1, &[1, 2, 3, 4, 5, 6]);
    assert_eq!(key.len(), 32);
    assert_ne!(key, image_key(1, 2, &[1, 2, 3, 4, 5, 6]));
    assert_ne!(key, image_key(2, 1, &[1, 2, 3, 4, 5, 7]));
    assert_eq!(key, image_key(2, 1, &[1, 2, 3, 4, 5, 6]));
}

#[test]
fn the_input_identity_covers_the_model_the_generator_and_the_input() {
    let region = Region {
        space: Space::ImageFrame,
        rect: [0., 0., 1., 1.],
        scale: 1.,
        overlap: 0,
    };
    let image = Buffer {
        handle: 0,
        bytes: 6,
        width: 2,
        height: 1,
        stride: 6,
        channels: 3,
        sample: Sample::U8,
        meaning: MaskGenerate::IMAGE,
        region,
        access: Access::Read,
    };
    let asked = MaskGenerate {
        generator: "blob".into(),
        input: None,
        coverage: Buffer {
            handle: 1,
            bytes: 2,
            stride: 2,
            channels: 1,
            meaning: Meaning::Coverage,
            access: Access::Write,
            ..image.clone()
        },
        image,
        image_key: "k".into(),
        candidate: None,
        edge: None,
    };
    let identity = input_identity(&asked, "v1").unwrap();
    assert_ne!(identity, input_identity(&asked, "v2").unwrap());
    let other = MaskGenerate {
        generator: "other".into(),
        ..asked.clone()
    };
    assert_ne!(identity, input_identity(&other, "v1").unwrap());
    let clicked = MaskGenerate {
        input: Some(ViewerInput::Prompt {
            clicks: vec![Click {
                x: 0.5,
                y: 0.5,
                positive: true,
            }],
            bounds: None,
        }),
        ..asked.clone()
    };
    assert_ne!(identity, input_identity(&clicked, "v1").unwrap());
    assert_eq!(identity, input_identity(&asked, "v1").unwrap());
    // Saved masks record these texts: a change to how they are made
    // makes every raster saved before it look made from another input.
    assert_eq!(
        image_key(2, 1, &[1, 2, 3, 4, 5, 6]),
        "3baabbb886c3e450a7e92a45f5b07c09"
    );
    assert_eq!(identity, "110ee2145f5b7f57");
    let bounded = MaskGenerate {
        input: Some(ViewerInput::Prompt {
            clicks: vec![
                Click {
                    x: 0.25,
                    y: 0.75,
                    positive: true,
                },
                Click {
                    x: 0.5,
                    y: 0.125,
                    positive: false,
                },
            ],
            bounds: Some(rawmakase_extensions::protocol::viewer::Bounds {
                x0: 0.1,
                y0: 0.2,
                x1: 0.3,
                y1: 0.4,
            }),
        }),
        ..asked
    };
    assert_eq!(input_identity(&bounded, "v1").unwrap(), "49e4bdcb46b415bb");
    // A kind of input mask generators don't take is refused, not recorded in
    // a form nobody chose.
    let boxed = MaskGenerate {
        input: Some(ViewerInput::Box {
            x0: 0.1,
            y0: 0.2,
            x1: 0.3,
            y1: 0.4,
        }),
        ..bounded
    };
    assert!(matches!(
        input_identity(&boxed, "v1"),
        Err(Failure::Failed(why)) if why.contains("box")
    ));
}

#[test]
fn errors_map_onto_what_the_drawer_says() {
    let error = |code: ErrorCode, message: &str| failure(RemoteError::new(code, message));
    assert_eq!(error(ErrorCode::Cancelled, "x"), Failure::Cancelled);
    assert_eq!(error(ErrorCode::Disabled, "x"), Failure::Cancelled);
    let setup = NeedsSetup {
        what: "the model".into(),
        bytes: 5,
    };
    assert_eq!(failure(setup.error()), Failure::NeedsSetup(setup));
    // A setup message this version can't read shows as it is.
    assert_eq!(
        error(ErrorCode::NeedsSetup, "download it"),
        Failure::Failed("download it".into())
    );
    assert_eq!(
        error(ErrorCode::Unavailable, "no runtime"),
        Failure::RuntimeUnavailable("no runtime".into())
    );
    assert_eq!(
        error(ErrorCode::Exited, "gone"),
        Failure::Failed("gone".into())
    );
}

#[test]
fn remap_input_for_crop_maps_box_and_clicks_into_crop_space() {
    let input = ViewerInput::Prompt {
        clicks: vec![Click {
            x: 0.5,
            y: 0.5,
            positive: true,
        }],
        bounds: Some(rawmakase_extensions::protocol::viewer::Bounds {
            x0: 0.45,
            y0: 0.45,
            x1: 0.55,
            y1: 0.55,
        }),
    };
    let remapped = remap_input_for_crop(input, [0.4, 0.4, 0.6, 0.6]);
    let ViewerInput::Prompt { clicks, bounds } = remapped else {
        panic!("expected prompt");
    };
    assert!((clicks[0].x - 0.5).abs() < 1e-5);
    assert!((clicks[0].y - 0.5).abs() < 1e-5);
    let b = bounds.expect("bounds");
    assert!((b.x0 - 0.25).abs() < 1e-5);
    assert!((b.y0 - 0.25).abs() < 1e-5);
    assert!((b.x1 - 0.75).abs() < 1e-5);
    assert!((b.y1 - 0.75).abs() < 1e-5);
}

#[test]
fn selection_focus_uses_box_first_and_viewport_for_contained_clicks() {
    let view = [0.3, 0.2, 0.6, 0.5];
    let click_inside = ViewerInput::Prompt {
        clicks: vec![Click {
            x: 0.45,
            y: 0.35,
            positive: true,
        }],
        bounds: None,
    };
    assert_eq!(
        selection_focus(Some(&click_inside), Some(view)),
        Some(SelectionFocus::Viewport(view))
    );
    assert_eq!(selection_focus(Some(&click_inside), None), None);

    // Click outside the viewport falls back to full photo.
    let click_outside = ViewerInput::Prompt {
        clicks: vec![Click {
            x: 0.9,
            y: 0.9,
            positive: true,
        }],
        bounds: None,
    };
    assert_eq!(selection_focus(Some(&click_outside), Some(view)), None);

    // A prompt box always takes precedence over the viewport.
    let box_prompt = ViewerInput::Prompt {
        clicks: vec![],
        bounds: Some(rawmakase_extensions::protocol::viewer::Bounds {
            x0: 0.4,
            y0: 0.3,
            x1: 0.5,
            y1: 0.4,
        }),
    };
    assert_eq!(
        selection_focus(Some(&box_prompt), Some(view)),
        Some(SelectionFocus::Box([0.4, 0.3, 0.5, 0.4]))
    );
}
