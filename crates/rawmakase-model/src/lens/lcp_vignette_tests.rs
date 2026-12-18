//! Synthetic regression tests for LCP focus-distance fallback and
//! `VignetteModelPiecewiseParam` handling. No installed profile data belongs here.
use super::*;

fn wrap_entries(entries: &str) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">
<photoshop:CameraProfiles><rdf:Seq>{entries}</rdf:Seq></photoshop:CameraProfiles>
</rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

fn synthetic_entry(
    focal: f32,
    aperture: f32,
    distance: Option<f32>,
    perspective_attrs: &str,
    vignette_body: &str,
) -> String {
    let dist = distance.map_or_else(String::new, |d| format!(r#" stCamera:FocusDistance="{d}""#));
    format!(
        r#"<rdf:li><rdf:Description stCamera:Make="Synthetic" stCamera:CameraRawProfile="True"
 stCamera:Lens="Test Zoom" stCamera:LensPrettyName="Synthetic Test Zoom"
 stCamera:ProfileName="Synthetic (Test Zoom)" stCamera:SensorFormatFactor="1"
 stCamera:FocalLength="{focal}" stCamera:ApertureValue="{aperture}"{dist}>
 <stCamera:PerspectiveModel><rdf:Description{perspective_attrs}>
  {vignette_body}
 </rdf:Description></stCamera:PerspectiveModel>
</rdf:Description></rdf:li>"#
    )
}

fn photo(focal: f32, f_number: f32, focus_distance: f32) -> Metadata {
    Metadata {
        make: "Synthetic".into(),
        model: "Body".into(),
        lens_model: "Test Zoom".into(),
        focal,
        aperture: f_number,
        focus_distance,
        width: 6000,
        height: 4000,
        ..Default::default()
    }
}

/// Converts a half-diagonal polynomial `1 + k1*r^2 + k2*r^4 + k3*r^6` on a 3:2
/// sensor into LCP model coefficients for a given `FocalLengthX`.
fn poly_vignette(fx: Option<f32>, nominal_fx: f32, k: [f32; 3]) -> String {
    let f = fx.unwrap_or(nominal_fx);
    let scale2 = f * f * 36. / 13.;
    let fx_attr = fx.map_or_else(String::new, |v| format!(r#" stCamera:FocalLengthX="{v}""#));
    format!(
        r#"<stCamera:VignetteModel{fx_attr} stCamera:VignetteModelParam1="{}" stCamera:VignetteModelParam2="{}" stCamera:VignetteModelParam3="{}"/>"#,
        k[0] * scale2,
        k[1] * scale2 * scale2,
        k[2] * scale2 * scale2 * scale2,
    )
}

#[test]
fn missing_focus_distance_vignette_picks_least_attenuated_of_near_three_metres_and_far() {
    let build = |slices: &[(f32, f32)]| -> Vec<Entry> {
        let body: String = slices
            .iter()
            .map(|&(fd, k1)| {
                synthetic_entry(
                    36.,
                    3.,
                    Some(fd),
                    "",
                    &poly_vignette(None, 1., [k1, 0., 0.]),
                )
            })
            .collect();
        parse(&wrap_entries(&body)).unwrap()
    };
    let gain = |entries: &[Entry], d: f32| {
        correction(entries, &photo(36., 2f32.powf(1.5), d))
            .unwrap()
            .vignetting_gain(1.)
    };

    // Stronger falloff at far (like Tamron 35-150 at 150 mm f/2.8): missing distance picks near.
    let far_darker = build(&[(0.75, -0.20), (10000., -0.60)]);
    let near = gain(&far_darker, 0.75);
    let far = gain(&far_darker, f32::INFINITY);
    assert!(far > near + 0.5);
    for unknown in [0., -1., f32::NAN] {
        assert!(
            (gain(&far_darker, unknown) - near).abs() < 1e-6,
            "unknown={unknown}"
        );
    }
    // Known intermediate distance still blends in 1/distance, and tiny positive
    // subnormal distances whose 1/d overflows f32 still clamp to near.
    let mid = gain(&far_darker, 3.);
    assert!(
        mid > near + 0.1 && mid < far - 0.1,
        "near={near} mid={mid} far={far}"
    );
    assert!((gain(&far_darker, 1e-40) - near).abs() < 1e-6);

    // Stronger falloff at near: missing distance picks far.
    let near_darker = build(&[(0.75, -0.60), (10000., -0.20)]);
    assert!((gain(&near_darker, 0.) - gain(&near_darker, f32::INFINITY)).abs() < 1e-6);

    // U-shaped falloff weakest around 3 m: missing distance picks 3 m.
    let u_shaped = build(&[(0.5, -0.60), (3., -0.20), (10000., -0.60)]);
    assert!((gain(&u_shaped, 0.) - gain(&u_shaped, 3.)).abs() < 1e-6);

    // An intermediate dip at 1 m is outside {near, 3 m, far}, so missing distance picks 3 m.
    let dip_at_1m = build(&[(0.5, -0.55), (1., -0.10), (3., -0.45), (10000., -0.60)]);
    assert!((gain(&dip_at_1m, 0.) - gain(&dip_at_1m, 3.)).abs() < 1e-6);
    assert!((gain(&dip_at_1m, 1.) - 1. / 0.90).abs() < 1e-5);
}

#[test]
fn missing_focus_distance_vignette_selects_whole_curve_by_corner_at_nominal_focal_scale() {
    // Crossing curves: one curve is brighter in the interior (r = 0.5) but darker at the
    // corner (r = 1.0); the other is darker at r = 0.5 but brighter at r = 1.0. Test both
    // orders (brighter-corner at near, and brighter-corner at far) so missing distance
    // must choose the whole curve by its corner attenuation.
    for brighter_corner_at_near in [true, false] {
        let (k_near, k_far) = if brighter_corner_at_near {
            ([-0.60, 0.10, 0.], [-0.25, -0.30, 0.])
        } else {
            ([-0.25, -0.30, 0.], [-0.60, 0.10, 0.])
        };
        let crossing_xml = wrap_entries(&format!(
            "{}{}",
            synthetic_entry(36., 3., Some(0.5), "", &poly_vignette(None, 1., k_near)),
            synthetic_entry(36., 3., Some(10000.), "", &poly_vignette(None, 1., k_far)),
        ));
        let crossing = parse(&crossing_xml).unwrap();
        let unknown = correction(&crossing, &photo(36., 2f32.powf(1.5), 0.)).unwrap();
        let far = correction(&crossing, &photo(36., 2f32.powf(1.5), f32::INFINITY)).unwrap();
        let near = correction(&crossing, &photo(36., 2f32.powf(1.5), 0.5)).unwrap();
        let expected = if brighter_corner_at_near { &near } else { &far };
        let other = if brighter_corner_at_near { &far } else { &near };
        assert!(expected.vignetting_gain(0.5) > other.vignetting_gain(0.5) + 0.05);
        assert!(expected.vignetting_gain(1.0) < other.vignetting_gain(1.0) - 0.15);
        for r in [0.25, 0.5, 0.75, 1.0] {
            assert!(
                (unknown.vignetting_gain(r) - expected.vignetting_gain(r)).abs() < 1e-6,
                "near={brighter_corner_at_near} r={r}: unknown={} expected={}",
                unknown.vignetting_gain(r),
                expected.vignetting_gain(r)
            );
        }
    }

    // Different VignetteModel FocalLengthX across focus distances at nominal focal 36 mm (fx_nom = 1.0):
    // - Model A has actual fx = 1.5 and model-space a1 = -1.2:
    //   at actual fx, corner atten = 1 - 1.2 * (13/36) / 1.5^2 = 0.807 (brighter),
    //   but at nominal fx = 1.0, corner atten = 1 - 1.2 * (13/36) = 0.567 (darker).
    // - Model B has actual fx = 1.0 and model-space a1 = -0.9:
    //   at both actual and nominal fx = 1.0, corner atten = 1 - 0.9 * (13/36) = 0.675.
    // Scoring at nominal focal scale picks Model B (even though Model A is brighter at its
    // actual fx), and evaluates Model B with its actual fx. Test both orientations.
    let model_a = r#"<stCamera:VignetteModel stCamera:FocalLengthX="1.5" stCamera:VignetteModelParam1="-1.2"/>"#;
    let model_b = r#"<stCamera:VignetteModel stCamera:FocalLengthX="1.0" stCamera:VignetteModelParam1="-0.9"/>"#;
    for b_at_near in [true, false] {
        let (v_near, v_far) = if b_at_near {
            (model_b, model_a)
        } else {
            (model_a, model_b)
        };
        let fx_diff_xml = wrap_entries(&format!(
            "{}{}",
            synthetic_entry(36., 3., Some(0.5), "", v_near),
            synthetic_entry(36., 3., Some(10000.), "", v_far),
        ));
        let fx_diff = parse(&fx_diff_xml).unwrap();
        let unknown = correction(&fx_diff, &photo(36., 2f32.powf(1.5), 0.)).unwrap();
        let far = correction(&fx_diff, &photo(36., 2f32.powf(1.5), f32::INFINITY)).unwrap();
        let near = correction(&fx_diff, &photo(36., 2f32.powf(1.5), 0.5)).unwrap();
        let (expected, other) = if b_at_near { (near, far) } else { (far, near) };
        assert!(other.vignetting_gain(1.) < expected.vignetting_gain(1.) - 0.1);
        assert!(
            (unknown.vignetting_gain(1.) - expected.vignetting_gain(1.)).abs() < 1e-6,
            "b_at_near={b_at_near}: unknown={} expected={} other={}",
            unknown.vignetting_gain(1.),
            expected.vignetting_gain(1.),
            other.vignetting_gain(1.),
        );
    }
}

#[test]
fn missing_focus_distance_perspective_defaults_to_three_metres() {
    let entry = |fd: f32, k1: f32, cx: f32, cr: f32| {
        synthetic_entry(
            36.,
            3.,
            Some(fd),
            &format!(
                r#" stCamera:ImageXCenter="{cx}" stCamera:ImageYCenter="0.5" stCamera:RadialDistortParam1="{k1}""#
            ),
            &format!(
                r#"<stCamera:ChromaticRedGreenModel stCamera:ScaleFactor="1" stCamera:RadialDistortParam1="{cr}"/>
  <stCamera:ChromaticBlueGreenModel stCamera:ScaleFactor="1" stCamera:RadialDistortParam1="{}"/>"#,
                -cr
            ),
        )
    };
    let xml = wrap_entries(&format!(
        "{}{}{}",
        entry(0.75, -0.08, 0.48, 0.004),
        entry(3., -0.04, 0.50, 0.002),
        entry(10000., -0.01, 0.52, 0.0005),
    ));
    let entries = parse(&xml).unwrap();
    let unknown = correction(&entries, &photo(36., 2f32.powf(1.5), 0.)).unwrap();
    let at_3m = correction(&entries, &photo(36., 2f32.powf(1.5), 3.)).unwrap();
    let at_inf = correction(&entries, &photo(36., 2f32.powf(1.5), f32::INFINITY)).unwrap();
    let at_near = correction(&entries, &photo(36., 2f32.powf(1.5), 0.75)).unwrap();

    assert_ne!(at_3m.centre, at_inf.centre);
    assert_ne!(at_3m.centre, at_near.centre);
    assert_eq!(unknown.centre, at_3m.centre);
    assert!(
        (unknown.distortion.as_ref().unwrap().eval(1.)
            - at_3m.distortion.as_ref().unwrap().eval(1.))
        .abs()
            < 1e-6
    );
    assert!(
        (unknown.distortion.as_ref().unwrap().eval(1.)
            - at_inf.distortion.as_ref().unwrap().eval(1.))
        .abs()
            > 5e-3
    );
    let u_ca = unknown.chromatic.as_ref().unwrap();
    let m3_ca = at_3m.chromatic.as_ref().unwrap();
    assert!((u_ca[0].eval(1.) - m3_ca[0].eval(1.)).abs() < 1e-6);
    assert!((u_ca[1].eval(1.) - m3_ca[1].eval(1.)).abs() < 1e-6);
}

#[test]
fn piecewise_vignette_overrides_polynomial_and_clamps_endpoints() {
    // On a 3:2 sensor with FocalLengthX = 1.0, corner model radius is sqrt(13)/6 ~= 0.600925.
    // Place knots from r = 0.10 to r = 0.50 so r = 0 exercises lower clamping and r = 1.0
    // (model r ~= 0.6009) exercises upper clamping.
    let vignette = r#"<stCamera:VignetteModel><rdf:Description stCamera:FocalLengthX="1.0" stCamera:VignetteModelParam1="-2.0">
   <stCamera:VignetteModelPiecewiseParam><rdf:Seq>
    <rdf:li>0.10, 0.96</rdf:li>
    <rdf:li>0.30, 0.80</rdf:li>
    <rdf:li>0.50, 0.50</rdf:li>
   </rdf:Seq></stCamera:VignetteModelPiecewiseParam>
  </rdf:Description></stCamera:VignetteModel>"#;
    let entries = parse(&wrap_entries(&synthetic_entry(36., 3., None, "", vignette))).unwrap();
    let c = correction(&entries, &photo(36., 2f32.powf(1.5), 0.)).unwrap();

    // Below first knot (r = 0.0 -> model r = 0.0 < 0.10): holds first knot value 0.96.
    assert!(
        (c.vignetting_gain(0.) - 1. / 0.96).abs() < 1e-5,
        "{}",
        c.vignetting_gain(0.)
    );
    // Mid-segment (half-diag r = 0.5 -> model r = 0.5 * sqrt(13)/6 ~= 0.300463, just past 0.30).
    let model_r_mid = 0.5 * (13f32).sqrt() / 6.;
    let expected_mid = 0.80 + (0.50 - 0.80) * ((model_r_mid - 0.30) / (0.50 - 0.30));
    assert!(
        (c.vignetting_gain(0.5) - 1. / expected_mid).abs() < 1e-4,
        "got {} expected {}",
        c.vignetting_gain(0.5),
        1. / expected_mid
    );
    // Past last knot (half-diag r = 1.0 -> model r ~= 0.6009 > 0.50): holds 0.50 flat (no extrapolation).
    assert!(
        (c.vignetting_gain(1.) - 1. / 0.50).abs() < 1e-5,
        "{}",
        c.vignetting_gain(1.)
    );

    // Explicit FocalLengthX scales piecewise knot radii: doubling fx halves model r
    // (corner model r ~= 0.300463 instead of 0.600925).
    let scaled = vignette.replace(r#"FocalLengthX="1.0""#, r#"FocalLengthX="2.0""#);
    let scaled_entries =
        parse(&wrap_entries(&synthetic_entry(36., 3., None, "", &scaled))).unwrap();
    let c2 = correction(&scaled_entries, &photo(36., 2f32.powf(1.5), 0.)).unwrap();
    assert!(
        (c2.vignetting_gain(1.) - 1. / expected_mid).abs() < 1e-4,
        "got {} expected {}",
        c2.vignetting_gain(1.),
        1. / expected_mid
    );
}

#[test]
fn piecewise_vignette_only_entry_parses_and_sets_identity() {
    let vignette = r#"<stCamera:VignetteModel rdf:parseType="Resource">
   <stCamera:VignetteModelPiecewiseParam><rdf:Seq>
    <rdf:li>0.0, 1.0</rdf:li>
    <rdf:li>0.600925, 0.5</rdf:li>
   </rdf:Seq></stCamera:VignetteModelPiecewiseParam>
  </stCamera:VignetteModel>"#;
    let xml = wrap_entries(&synthetic_entry(36., 3., None, "", vignette));
    let entries = parse(&xml).unwrap();
    assert!(entries[0].vignette.is_some());
    assert!(entries[0].identity().vignette);

    let library = Library::from_texts([("piecewise.lcp", xml.as_str())]);
    let m = photo(36., 2f32.powf(1.5), 0.);
    let profiles = library.for_photo(&m);
    let cand = profiles.auto(&m).expect("piecewise-only profile matches");
    let c = cand.correction(&m).expect("valid piecewise correction");
    assert!(
        (c.vignetting_gain(1.) - 2.0).abs() < 1e-4,
        "{}",
        c.vignetting_gain(1.)
    );
}

#[test]
fn degenerate_piecewise_vignette_falls_back_to_polynomial() {
    let cases = [
        // Duplicate radius (observed in real Adobe profiles).
        "<rdf:li>0.001, 1.0</rdf:li><rdf:li>0.001, 1.0</rdf:li>",
        // Decreasing radius.
        "<rdf:li>0.4, 0.8</rdf:li><rdf:li>0.2, 0.9</rdf:li>",
        // Single knot.
        "<rdf:li>0.0, 1.0</rdf:li>",
        // Non-positive attenuation.
        "<rdf:li>0.0, 1.0</rdf:li><rdf:li>0.5, 0.0</rdf:li>",
        // Negative radius.
        "<rdf:li>-0.1, 1.0</rdf:li><rdf:li>0.5, 0.8</rdf:li>",
        // Malformed entry.
        "<rdf:li>0.0, 1.0</rdf:li><rdf:li>not-a-pair</rdf:li>",
    ];
    for items in cases {
        let with_poly = format!(
            r#"<stCamera:VignetteModel><rdf:Description stCamera:FocalLengthX="1.0" stCamera:VignetteModelParam1="-0.5">
   <stCamera:VignetteModelPiecewiseParam><rdf:Seq>{items}</rdf:Seq></stCamera:VignetteModelPiecewiseParam>
  </rdf:Description></stCamera:VignetteModel>"#
        );
        let entries = parse(&wrap_entries(&synthetic_entry(
            36., 3., None, "", &with_poly,
        )))
        .unwrap();
        let c = correction(&entries, &photo(36., 2f32.powf(1.5), 0.)).unwrap();
        let expected_atten = 1. - 0.5 * (13. / 36.);
        assert!(
            (c.vignetting_gain(1.) - 1. / expected_atten).abs() < 1e-5,
            "items={items}: got {} expected {}",
            c.vignetting_gain(1.),
            1. / expected_atten
        );

        // Without polynomial params, a degenerate piecewise table yields no vignette model.
        let without_poly = format!(
            r#"<stCamera:VignetteModel><rdf:Description stCamera:FocalLengthX="1.0">
   <stCamera:VignetteModelPiecewiseParam><rdf:Seq>{items}</rdf:Seq></stCamera:VignetteModelPiecewiseParam>
  </rdf:Description></stCamera:VignetteModel>"#
        );
        let entries = parse(&wrap_entries(&synthetic_entry(
            36.,
            3.,
            None,
            "",
            &without_poly,
        )))
        .unwrap();
        assert!(entries[0].vignette.is_none(), "items={items}");
    }
}

#[test]
fn mixed_piecewise_and_polynomial_entries_interpolate_in_attenuation_space() {
    // At av = 2.0: piecewise table giving corner attenuation 0.40 at model r = sqrt(13)/6.
    // At av = 4.0: polynomial giving corner attenuation 0.80 at model r = sqrt(13)/6.
    // At av = 3.0 (midpoint): blended attenuation is 0.60, gain is 1 / 0.60.
    let corner_model_r = (13f32).sqrt() / 6.;
    let pw = format!(
        r#"<stCamera:VignetteModel><rdf:Description stCamera:FocalLengthX="1.0">
   <stCamera:VignetteModelPiecewiseParam><rdf:Seq>
    <rdf:li>0.0, 1.0</rdf:li>
    <rdf:li>{corner_model_r}, 0.40</rdf:li>
   </rdf:Seq></stCamera:VignetteModelPiecewiseParam>
  </rdf:Description></stCamera:VignetteModel>"#
    );
    let poly = poly_vignette(Some(1.), 1., [-0.20, 0., 0.]);
    let xml = wrap_entries(&format!(
        "{}{}",
        synthetic_entry(36., 2., None, "", &pw),
        synthetic_entry(36., 4., None, "", &poly),
    ));
    let entries = parse(&xml).unwrap();
    let c = correction(&entries, &photo(36., 2f32.powf(1.5), 0.)).unwrap();
    assert!(
        (c.vignetting_gain(1.) - 1. / 0.60).abs() < 1e-4,
        "got {} expected {}",
        c.vignetting_gain(1.),
        1. / 0.60
    );
}

#[test]
fn non_finite_corner_score_does_not_beat_valid_candidates() {
    // At nominal FocalLength=1 / SensorFormatFactor=1, r_nom ~= 21.63 so r_nom^4 ~= 2.2e5
    // and r_nom^6 ~= 1e8. Test both pure +inf overflow (beats finite scores under total_cmp
    // on all architectures) and +inf + (-inf) = NaN overflow.
    let valid_far = poly_vignette(Some(1.), 1., [-0.30, 0., 0.]);
    for overflowing in [
        r#"<stCamera:VignetteModel stCamera:FocalLengthX="100" stCamera:VignetteModelParam1="0" stCamera:VignetteModelParam2="1e34" stCamera:VignetteModelParam3="0"/>"#,
        r#"<stCamera:VignetteModel stCamera:FocalLengthX="100" stCamera:VignetteModelParam1="0" stCamera:VignetteModelParam2="1e34" stCamera:VignetteModelParam3="-1e31"/>"#,
    ] {
        let xml = wrap_entries(&format!(
            "{}{}",
            synthetic_entry(1., 3., Some(0.5), "", overflowing),
            synthetic_entry(1., 3., Some(10000.), "", &valid_far),
        ));
        let entries = parse(&xml).unwrap();
        let unknown = correction(&entries, &photo(1., 2f32.powf(1.5), 0.)).unwrap();
        let far = correction(&entries, &photo(1., 2f32.powf(1.5), f32::INFINITY)).unwrap();
        assert!((unknown.vignetting_gain(1.) - far.vignetting_gain(1.)).abs() < 1e-5);
    }
}
