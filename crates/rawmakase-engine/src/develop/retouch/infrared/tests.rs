use super::*;
use crate::camera_data::{InfraredSlot, Metadata, Source};
use crate::develop::PreviewRenderer;
use crate::model::recipe::Recipe;
use std::sync::atomic::AtomicBool;

/// The holder around the film, in samples: it passes almost no infrared.
const HOLDER: usize = 12;
/// The film's infrared level at its left edge.
const LEVEL: f32 = 60000.;

/// A mark on the film, in the infrared and, dimmed, in the colour.
#[derive(Clone, Copy)]
enum Mark {
    /// A disc: its centre, radius and the share of the infrared it blocks.
    Speck([usize; 2], usize, f32),
    /// A straight line `width` samples wide from one point to another, blocking
    /// that share of the infrared.
    Line([usize; 2], [usize; 2], f32, f32),
}

impl Mark {
    /// The share of the infrared this mark blocks at (`x`, `y`).
    fn loss(&self, x: usize, y: usize) -> f32 {
        let (x, y) = (x as f32, y as f32);
        match *self {
            Mark::Speck([cx, cy], r, loss) => {
                let d = (x - cx as f32).hypot(y - cy as f32);
                if d <= r as f32 { loss } else { 0. }
            }
            Mark::Line([x0, y0], [x1, y1], width, loss) => {
                let (x0, y0, x1, y1) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
                let (dx, dy) = (x1 - x0, y1 - y0);
                let t = (((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                let d = (x - x0 - t * dx).hypot(y - y0 - t * dy);
                if d <= width / 2. { loss } else { 0. }
            }
        }
    }
}

/// What a synthetic film scan holds beyond its marks.
#[derive(Clone)]
struct Film {
    width: usize,
    height: usize,
    /// How much the infrared falls from the left edge to the right.
    gradient: f32,
    /// A soft band of the picture the dyes leave in the infrared (its ghost): its
    /// columns, and how much darker it is.
    ghost: Option<(std::ops::Range<usize>, f32)>,
    /// The deterministic grain's amplitude, a share of the level.
    grain: f32,
}

impl Default for Film {
    fn default() -> Self {
        Self {
            width: 320,
            height: 240,
            gradient: 0.05,
            ghost: None,
            grain: 0.004,
        }
    }
}

/// A grain value in [-1, 1) for a sample, the same each run.
fn grain(x: usize, y: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b9) ^ (y as u32).wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    (h % 2001) as f32 / 1000. - 1.
}

impl Film {
    fn holder(&self, x: usize, y: usize) -> bool {
        x < HOLDER || y < HOLDER || x >= self.width - HOLDER || y >= self.height - HOLDER
    }
    /// The film's infrared at (`x`, `y`) without marks.
    fn level(&self, x: usize, y: usize) -> f32 {
        let mut v = LEVEL * (1. - self.gradient * x as f32 / self.width as f32);
        if let Some((columns, dip)) = &self.ghost {
            // Soft edges, ten samples wide.
            let inside = |x: f32| {
                ((x - columns.start as f32) / 10.).clamp(0., 1.)
                    * ((columns.end as f32 - x) / 10.).clamp(0., 1.)
            };
            v *= 1. - dip * inside(x as f32);
        }
        v * (1. + self.grain * grain(x, y))
    }
    /// The plane of this film with `marks`.
    fn plane(&self, marks: &[Mark]) -> InfraredPlane {
        let mut samples = vec![0u16; self.width * self.height];
        for y in 0..self.height {
            for x in 0..self.width {
                samples[y * self.width + x] = if self.holder(x, y) {
                    2000
                } else {
                    let loss = marks.iter().map(|m| m.loss(x, y)).fold(0., f32::max);
                    (self.level(x, y) * (1. - loss)) as u16
                };
            }
        }
        InfraredPlane::new(self.width as u32, self.height as u32, samples).unwrap()
    }
    /// The colour of this film where it isn't marked: a smooth picture, in linear
    /// ProPhoto.
    fn clean(&self, x: usize, y: usize) -> [f32; 3] {
        let v = 0.2 + 0.3 * x as f32 / self.width as f32 + 0.1 * y as f32 / self.height as f32;
        [v, v * 0.8, v * 0.6]
    }
    /// A rendered file of this film with `marks`, opened as `photo::open_source`
    /// opens one (its pseudo-scene) and recovered, with the plane `plane` gives. The
    /// marks darken the colour by half.
    fn photo(&self, marks: &[Mark], plane: Plane) -> Arc<CameraImage> {
        let pixels = (0..self.width * self.height)
            .map(|i| {
                let (x, y) = (i % self.width, i / self.width);
                let dim = if marks.iter().any(|m| m.loss(x, y) > 0.) {
                    0.5
                } else {
                    1.
                };
                self.clean(x, y).map(|v| v * dim)
            })
            .collect();
        let (w, h) = (self.width as u32, self.height as u32);
        let plane = match plane {
            Plane::Own => Some(self.plane(marks)),
            Plane::Other(plane) => Some(plane),
            Plane::None => None,
        };
        let image = crate::develop::rendered::to_scene(CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels,
            metadata: Metadata {
                source: Source::Rendered,
                width: w,
                height: h,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                has_infrared: plane.is_some(),
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: plane
                .map(|p| InfraredSlot::new(Arc::new(p)))
                .unwrap_or_default(),
        });
        Arc::new(crate::develop::quality::with_recovered(image, Cancel::NEVER).unwrap())
    }
}

/// Which plane a synthetic photo has.
enum Plane {
    /// Its film's, with its marks.
    Own,
    Other(InfraredPlane),
    None,
}

/// The recovered image of `photo`, which healing starts from.
fn recovered(photo: &CameraImage) -> Arc<CameraImage> {
    crate::develop::quality::recovered(photo, Cancel::NEVER).unwrap()
}

/// The mask of `p` at `threshold`, its film found.
fn mask_at(p: &InfraredPlane, threshold: f32) -> Vec<bool> {
    let analysis = mask::analyse(p, Cancel::NEVER).unwrap();
    let film = analysis.film.as_ref().expect("film");
    mask::mask(film, p, analysis.width, analysis.height, threshold)
}

/// The film's own area as the analysis finds it.
fn film_of(p: &InfraredPlane) -> Vec<bool> {
    let analysis = mask::analyse(p, Cancel::NEVER).unwrap();
    analysis.film.expect("film").inside
}

fn at(sensitivity: f32) -> InfraredDust {
    InfraredDust::new(true, sensitivity)
}

const ON: InfraredDust = InfraredDust::new(true, 50.);

/// A dark speck and a thin hair are found, each with its edge.
#[test]
fn a_speck_and_a_thin_hair_are_found() {
    let film = Film::default();
    let speck = Mark::Speck([100, 80], 3, 0.15);
    let hair = Mark::Line([150, 140], [230, 170], 3., 0.1);
    let p = film.plane(&[speck, hair]);
    let mask = mask_at(&p, ON.threshold());
    let w = film.width;
    assert!(mask[80 * w + 100], "the speck");
    // Dilated past the speck's own radius.
    assert!(mask[80 * w + 104]);
    let on_hair = (150..=230)
        .filter(|x| {
            let y = 140 + (x - 150) * 30 / 80;
            mask[y * w + x]
        })
        .count();
    assert!(on_hair > 75, "the hair: {on_hair} of 81 of its samples");
    assert_eq!(mask::components(&mask, w, film.height).len(), 2);
}

/// A smooth ghost of the picture, a gradient across the frame and grain are
/// film, not dust: nothing is found in them at any sensitivity.
#[test]
fn a_ghost_a_gradient_and_grain_are_not_dust() {
    let film = Film {
        gradient: 0.3,
        ghost: Some((120..200, 0.06)),
        grain: 0.006,
        ..Film::default()
    };
    let p = film.plane(&[]);
    for sensitivity in [0., 50., 100.] {
        let mask = mask_at(&p, at(sensitivity).threshold());
        let found = mask.iter().filter(|m| **m).count();
        assert_eq!(found, 0, "at {sensitivity}");
    }
}

/// Nothing is found outside the film: not the holder, nor a speck on it, nor one
/// at the film's very edge, where the holder darkens the infrared as dust does.
#[test]
fn nothing_is_found_outside_the_film() {
    let film = Film::default();
    let p = film.plane(&[
        Mark::Speck([HOLDER + 3, 100], 3, 0.3),
        Mark::Speck([150, HOLDER + 5], 3, 0.3),
        Mark::Speck([160, 120], 3, 0.3),
    ]);
    let inside = film_of(&p);
    let mask = mask_at(&p, at(100.).threshold());
    for (i, m) in mask.iter().enumerate() {
        let (x, y) = (i % film.width, i / film.width);
        if *m {
            assert!(inside[i], "found outside the film at {x},{y}");
        }
        if film.holder(x, y) {
            assert!(!inside[i], "the holder counted as film at {x},{y}");
        }
    }
    assert!(mask[120 * film.width + 160], "the speck inside the film");
    assert!(!mask[100 * film.width + HOLDER + 3]);
}

/// A higher sensitivity never finds fewer pixels: each mask holds the last.
#[test]
fn a_higher_sensitivity_never_finds_less() {
    let film = Film {
        grain: 0.01,
        ..Film::default()
    };
    let marks: Vec<Mark> = (0..12)
        .map(|k| Mark::Speck([50 + 20 * k, 60 + 9 * k], 1 + k % 3, 0.01 + 0.01 * k as f32))
        .chain([Mark::Line([60, 200], [260, 190], 2., 0.04)])
        .collect();
    let p = film.plane(&marks);
    let analysis = mask::analyse(&p, Cancel::NEVER).unwrap();
    let f = analysis.film.as_ref().unwrap();
    let mut last: Option<Vec<bool>> = None;
    let mut counts = Vec::new();
    for sensitivity in (0..=100).step_by(5) {
        let mask = mask::mask(
            f,
            &p,
            film.width,
            film.height,
            at(sensitivity as f32).threshold(),
        );
        if let Some(last) = &last {
            let lost = last.iter().zip(&mask).filter(|(a, b)| **a && !**b).count();
            assert_eq!(lost, 0, "{lost} pixels lost at {sensitivity}");
        }
        counts.push(mask.iter().filter(|m| **m).count());
        last = Some(mask);
    }
    assert!(counts.first() < counts.last(), "{counts:?}");
}

/// Healing brings each defect to its surroundings, and changes nothing outside the
/// mask.
#[test]
fn healing_brings_defects_to_their_surroundings_and_nothing_else() {
    let film = Film::default();
    let marks = [
        Mark::Speck([100, 80], 4, 0.2),
        Mark::Speck([200, 150], 3, 0.2),
        Mark::Line([150, 180], [210, 175], 3., 0.15),
    ];
    let photo = film.photo(&marks, Plane::Own);
    let before = recovered(&photo);
    let healed = cleaned(&before, &ON, Cancel::NEVER).unwrap();
    let mask = mask_at(&film.plane(&marks), ON.threshold());
    let rendered = |p: [f32; 3]| crate::develop::rendered::rendered_from_scene(p);
    let mut worst = 0f32;
    for (i, m) in mask.iter().enumerate() {
        let (x, y) = (i % film.width, i / film.width);
        if !*m {
            assert_eq!(
                healed.pixels[i], before.pixels[i],
                "outside the mask at {x},{y}"
            );
            continue;
        }
        let want = film.clean(x, y);
        let got = rendered(healed.pixels[i]);
        for c in 0..3 {
            worst = worst.max((got[c] / want[c] - 1.).abs());
        }
    }
    assert!(
        worst < 0.08,
        "a healed pixel {worst:.3} from its clean value"
    );
    let found = found(&photo, &ON).expect("found");
    assert_eq!(found.regions.len(), 3);
    assert_eq!(found.pixels, mask.iter().filter(|m| **m).count());
    assert!(found.from_donor > 0);
}

/// A region with no clean film near enough for a donor (a scratch across the film)
/// is filled by the membrane alone, still meeting its surroundings.
#[test]
fn a_region_without_a_clean_donor_is_filled_by_the_membrane() {
    let film = Film {
        width: 800,
        height: 600,
        ..Film::default()
    };
    let scratch = Mark::Line([50, 300], [750, 300], 3., 0.2);
    let photo = film.photo(&[scratch], Plane::Own);
    let before = recovered(&photo);
    let healed = cleaned(&before, &ON, Cancel::NEVER).unwrap();
    let found = found(&photo, &ON).expect("found");
    assert_eq!(found.refused, None);
    assert_eq!((found.from_donor, found.diffused), (0, 1));
    for x in (60..740).step_by(40) {
        let i = 300 * film.width + x;
        let got = crate::develop::rendered::rendered_from_scene(healed.pixels[i]);
        let want = film.clean(x, 300);
        assert!(
            (got[0] / want[0] - 1.).abs() < 0.03,
            "at {x}: {got:?} {want:?}"
        );
    }
}

/// Planes [`mask`]'s rules refuse, over `film`'s grid, each with what it is and the
/// refusal: film in one corner only, a holder's bar inside the film, and a pattern
/// as dark as dust everywhere.
fn refused_planes(film: &Film) -> Vec<(&'static str, InfraredPlane, Refusal)> {
    let (w, h) = (film.width, film.height);
    // Film in one corner only: the rest is the holder.
    let corner = InfraredPlane::new(
        w as u32,
        h as u32,
        (0..w * h)
            .map(|i| {
                if i % w < w / 3 && i / w < h / 3 {
                    60000
                } else {
                    2000
                }
            })
            .collect(),
    )
    .unwrap();
    // The holder's dark bar across the middle of a bright frame, enclosed by it.
    let bar = InfraredPlane::new(
        w as u32,
        h as u32,
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if film.holder(x, y) || ((110..130).contains(&y) && (40..280).contains(&x)) {
                    2000
                } else {
                    60000
                }
            })
            .collect(),
    )
    .unwrap();
    // The picture's ghost as dark as dust everywhere: a fine pattern the local level
    // can't follow.
    let patterned = film.plane(
        &(0..(w - 2 * HOLDER) / 8)
            .flat_map(|i| {
                (0..(h - 2 * HOLDER) / 8)
                    .map(move |j| Mark::Speck([HOLDER + 4 + 8 * i, HOLDER + 4 + 8 * j], 2, 0.1))
            })
            .collect::<Vec<_>>(),
    );
    vec![
        ("film in a corner", corner, Refusal::NoFilm),
        ("a holder inside", bar, Refusal::Holder),
        ("a mask on everything", patterned, Refusal::TooMuch(0.)),
    ]
}

/// A plane without a quarter of film, or a holder inside the film, is refused, and
/// so is a mask covering more of the film than dust does: nothing is healed, and
/// the photo renders as it is.
#[test]
fn a_plane_that_doesnt_look_like_a_scan_heals_nothing() {
    let film = Film::default();
    for (what, plane, want) in refused_planes(&film) {
        let photo = film.photo(&[], Plane::Other(plane));
        let before = recovered(&photo);
        let healed = cleaned(&before, &ON, Cancel::NEVER).unwrap();
        assert!(Arc::ptr_eq(&healed, &before), "{what}: healed");
        let found = found(&photo, &ON).expect("found");
        assert!(found.regions.is_empty(), "{what}");
        match (found.refused, want) {
            (Some(Refusal::TooMuch(percent)), Refusal::TooMuch(_)) => {
                assert!(percent > 100. * mask::MAX_MASK, "{what}: {percent}")
            }
            (got, want) => assert_eq!(got, Some(want), "{what}"),
        }
    }
}

/// A photo is let go of once nothing else holds it, whether its plane was refused
/// or healed: what its recovered image keeps of the plane never holds the recovered
/// image itself.
#[test]
fn a_refused_or_healed_photo_is_let_go_of() {
    let film = Film::default();
    let marks = [Mark::Speck([100, 80], 4, 0.2)];
    let planes = refused_planes(&film)
        .into_iter()
        .map(|(what, plane, refusal)| (what, plane, Some(refusal)))
        .chain([("healed", film.plane(&marks), None)]);
    let mut kept = Vec::new();
    for (what, plane, refusal) in planes {
        let photo = film.photo(&marks, Plane::Other(plane));
        let before = recovered(&photo);
        let weak = Arc::downgrade(&before);
        let out = cleaned(&before, &ON, Cancel::NEVER).unwrap();
        let found = found(&photo, &ON).expect("found");
        assert_eq!(found.refused.is_some(), refusal.is_some(), "{what}");
        drop((out, found, before, photo));
        if weak.upgrade().is_some() {
            kept.push(what);
        }
    }
    assert!(kept.is_empty(), "photos kept: {kept:?}");
}

/// A plane that isn't the colour image's size is never used, nor resampled: the
/// photo renders as it is.
#[test]
fn a_plane_of_another_size_is_never_used() {
    let film = Film::default();
    let marks = [Mark::Speck([100, 80], 4, 0.3)];
    let other = Film {
        width: film.width + 2,
        ..film.clone()
    };
    let photo = film.photo(&marks, Plane::Other(other.plane(&marks)));
    let before = recovered(&photo);
    assert!(Arc::ptr_eq(
        &cleaned(&before, &ON, Cancel::NEVER).unwrap(),
        &before
    ));
    assert_eq!(applies(&photo, &ON), None);
    assert!(found(&photo, &ON).is_none());
}

/// An exact 2:1 AI Upscale image carrying its 1× infrared plane uses the plane
/// and scales the repair constants to match the 2× resolution.
#[test]
fn a_2x_upscaled_image_uses_exact_2_to_1_plane_and_heals() {
    let film = Film::default();
    let marks = [Mark::Speck([100, 80], 4, 0.3)];
    let photo_1x = film.photo(&marks, Plane::Own);
    let (w2, h2) = (photo_1x.width * 2, photo_1x.height * 2);
    let mut pixels_2x = vec![[0.0; 3]; (w2 * h2) as usize];
    for y in 0..h2 {
        for x in 0..w2 {
            pixels_2x[(y * w2 + x) as usize] =
                photo_1x.pixels[((y / 2) * photo_1x.width + (x / 2)) as usize];
        }
    }
    let upscaled = CameraImage {
        width: w2,
        height: h2,
        recovered: Default::default(),
        pixels: pixels_2x.into(),
        metadata: photo_1x.metadata.scaled_2x(),
        infrared: photo_1x.infrared.clone(),
        ..(*photo_1x).clone()
    };
    assert!(applies(&upscaled, &ON).is_some());
    let before = recovered(&upscaled);
    let after = cleaned(&before, &ON, Cancel::NEVER).unwrap();
    assert!(!Arc::ptr_eq(&after, &before));
    let speck_2x = (160 * w2 + 200) as usize;
    let clean_2x = (160 * w2 + 240) as usize;
    assert!(
        (after.pixels[speck_2x][0] - after.pixels[clean_2x][0]).abs() < 0.02
            && after.pixels[speck_2x][0] > before.pixels[speck_2x][0] + 0.04,
        "2× speck should be healed to background: before={:?}, after={:?}, clean={:?}",
        before.pixels[speck_2x],
        after.pixels[speck_2x],
        after.pixels[clean_2x]
    );
}

/// The analysis is made once a photo, the mask and healing once a sensitivity:
/// asked again, the same image; at another sensitivity, another, without analysing
/// again; and what was found at the last sensitivity is never shown for another.
/// Another decode (of a replaced file) starts with nothing.
#[test]
fn healing_is_kept_per_sensitivity_and_never_shown_for_another() {
    let film = Film::default();
    let marks = [
        Mark::Speck([100, 80], 4, 0.2),
        Mark::Speck([200, 150], 2, 0.03),
    ];
    let photo = film.photo(&marks, Plane::Own);
    let before = recovered(&photo);
    let first = cleaned(&before, &ON, Cancel::NEVER).unwrap();
    assert!(Arc::ptr_eq(
        &cleaned(&before, &ON, Cancel::NEVER).unwrap(),
        &first
    ));
    assert!(found(&photo, &ON).is_some());
    let higher = at(90.);
    assert!(
        found(&photo, &higher).is_none(),
        "another sensitivity's result"
    );
    let second = cleaned(&before, &higher, Cancel::NEVER).unwrap();
    assert!(!Arc::ptr_eq(&second, &first));
    let kept = found(&photo, &higher).expect("found");
    assert_eq!(kept.analysis_seconds, 0., "analysed again");
    assert!(
        found(&photo, &ON).is_none(),
        "the last sensitivity's result"
    );
    // The file replaced: a decode of its own, with nothing found yet.
    let replaced = film.photo(&marks, Plane::Own);
    assert!(found(&replaced, &higher).is_none());
}

/// A cancelled render heals nothing and keeps nothing healed; the next render
/// heals.
#[test]
fn a_cancelled_heal_keeps_nothing() {
    let film = Film::default();
    let photo = film.photo(&[Mark::Speck([100, 80], 4, 0.2)], Plane::Own);
    let before = recovered(&photo);
    let stop = AtomicBool::new(true);
    assert!(cleaned(&before, &ON, Cancel::new(&stop)).is_err());
    assert!(found(&photo, &ON).is_none());
    let healed = cleaned(&before, &ON, Cancel::NEVER).unwrap();
    assert!(!Arc::ptr_eq(&healed, &before));
    assert!(found(&photo, &ON).is_some());
}

/// The value at (`x`, `y`) of `r`, the mean of its channels.
fn grey(r: &crate::rendered::Rendered, x: usize, y: usize) -> f32 {
    r.pixels[y * r.width as usize + x].iter().sum::<f32>() / 3.
}

/// The speck's darkness in `r`, where the speck lies at (`x`, `y`) and its
/// surroundings `d` pixels right: 1 for none.
fn darkness(r: &crate::rendered::Rendered, x: usize, y: usize, d: usize) -> f32 {
    grey(r, x, y) / grey(r, x + d, y)
}

/// The film the render tests draw, with one speck at (160, 120).
fn speckled() -> (Film, [Mark; 1]) {
    (Film::default(), [Mark::Speck([160, 120], 5, 0.3)])
}

/// An export, a Library preview (the whole photo at a smaller size) and Develop at
/// Fit and at 100% all show the photo healed with the switch on, and the dust with
/// it off; Fit and 100% agree at the dust.
#[test]
fn every_render_heals_with_the_switch_on() {
    let (film, marks) = speckled();
    let photo = film.photo(&marks, Plane::Own);
    let renders = |dust: InfraredDust| {
        let r = Recipe {
            infrared_dust: dust,
            sharpening: 0.,
            ..Recipe::for_rendered(&photo.metadata)
        };
        let valid = r.checked().unwrap();
        let export = crate::develop::render(&photo, &valid, 0, Cancel::NEVER).unwrap();
        let library = crate::develop::render_fitted(&photo, &r, 160, Cancel::NEVER).unwrap();
        let backend = crate::develop::ExportBackend::cpu_only()
            .render_export(
                &photo,
                &valid,
                None,
                160,
                crate::color::OutputSpace::Srgb,
                crate::develop::ExportFormat::F32,
                Cancel::NEVER,
            )
            .unwrap();
        let backend = crate::rendered::Rendered {
            width: backend.width(),
            height: backend.height(),
            pixels: backend.pixels().to_vec(),
        };
        let mut develop = PreviewRenderer::default();
        let fit = develop
            .render(&photo, &r, 160, None, Cancel::NEVER)
            .unwrap();
        let full = develop
            .render(&photo, &r, 0, Some([140, 100, 40, 40]), Cancel::NEVER)
            .unwrap();
        [
            ("export", darkness(&export, 160, 120, 12)),
            ("library", darkness(&library, 80, 60, 6)),
            ("export backend", darkness(&backend, 80, 60, 6)),
            ("fit", darkness(&fit, 80, 60, 6)),
            ("100%", darkness(&full, 20, 20, 12)),
        ]
    };
    let off = renders(InfraredDust::default());
    let on = renders(ON);
    for ((what, off), (_, on)) in off.iter().zip(&on) {
        assert!(
            *off < 0.9,
            "{what}: the dust shows with the switch off ({off})"
        );
        assert!((on - 1.).abs() < 0.04, "{what}: healed to {on}");
    }
    let (fit, full) = (on[3].1, on[4].1);
    assert!((fit - full).abs() < 0.04, "Fit {fit} and 100% {full}");
}

/// A preset's tile of a scan larger than the tiles' reduced copy shows it healed:
/// the copy, which has no plane of its own, is reduced from the healed image.
#[test]
fn a_preset_tile_shows_the_scan_healed() {
    let film = Film {
        width: 1400,
        height: 1000,
        ..Film::default()
    };
    let photo = film.photo(&[Mark::Speck([700, 500], 9, 0.3)], Plane::Own);
    let tile = |dust: InfraredDust| {
        let r = Recipe {
            infrared_dust: dust,
            ..Recipe::for_rendered(&photo.metadata)
        };
        let mut tiles = crate::develop::thumbnails::ThumbnailRenderer::default();
        let tile = tiles.render(&photo, &r, 300, Cancel::NEVER).unwrap();
        // The speck at the tile's middle, its surroundings a tenth of the tile right.
        let (w, h) = (tile.width as usize, tile.height as usize);
        darkness(&tile, w / 2, h / 2, w / 10)
    };
    let (off, on) = (tile(InfraredDust::default()), tile(ON));
    assert!(off < 0.9, "the dust shows with the switch off ({off})");
    assert!((on - 1.).abs() < 0.04, "healed to {on}");
}

/// A photo without a plane renders the same whatever its Infrared Dust Removal
/// says.
#[test]
fn a_photo_without_infrared_renders_the_same_either_way() {
    let (film, marks) = speckled();
    let plain = film.photo(&marks, Plane::None);
    let render = |dust: InfraredDust| {
        let r = Recipe {
            infrared_dust: dust,
            ..Recipe::for_rendered(&plain.metadata)
        };
        let export =
            crate::develop::render(&plain, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let fit = PreviewRenderer::default()
            .render(&plain, &r, 160, None, Cancel::NEVER)
            .unwrap();
        (export.pixels, fit.pixels)
    };
    assert_eq!(render(ON), render(InfraredDust::default()));
}

/// The GPU's export path renders the healed photo, as the CPU's does.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn the_gpu_export_heals_as_the_cpu_does() {
    let (film, marks) = speckled();
    let photo = film.photo(&marks, Plane::Own);
    let r = Recipe {
        infrared_dust: ON,
        sharpening: 0.,
        ..Recipe::for_rendered(&photo.metadata)
    };
    let valid = r.checked().unwrap();
    let render = |backend: crate::develop::ExportBackend| {
        let out = backend
            .render_export(
                &photo,
                &valid,
                None,
                0,
                crate::color::OutputSpace::Srgb,
                crate::develop::ExportFormat::F32,
                Cancel::NEVER,
            )
            .unwrap();
        let rendered = crate::rendered::Rendered {
            width: out.width(),
            height: out.height(),
            pixels: out.pixels().to_vec(),
        };
        (
            darkness(&rendered, 160, 120, 12),
            backend.status().gpu_renders,
        )
    };
    let (gpu, gpu_renders) = render(crate::develop::ExportBackend::new(
        crate::develop::ExportBackendPolicy::Auto,
    ));
    let (cpu, _) = render(crate::develop::ExportBackend::cpu_only());
    assert_eq!(gpu_renders, 1, "rendered on the CPU");
    assert!((gpu - 1.).abs() < 0.04, "the GPU healed to {gpu}");
    assert!((gpu - cpu).abs() < 0.01, "GPU {gpu}, CPU {cpu}");
}

/// A large scan with its dust healed, and the same with the removal off, for
/// what reduces it before it renders.
fn large_speckled() -> (Arc<CameraImage>, Recipe, Recipe) {
    let film = Film {
        width: 1400,
        height: 1000,
        ..Film::default()
    };
    let photo = film.photo(&[Mark::Speck([700, 500], 6, 0.3)], Plane::Own);
    let on = Recipe {
        infrared_dust: ON,
        ..Recipe::for_rendered(&photo.metadata)
    };
    let off = Recipe::for_rendered(&photo.metadata);
    (photo, on, off)
}

/// The Tone Curve's histogram of a scan larger than its reduced copy measures the
/// healed scan: the copy is reduced from the healed image, the plane being the
/// full-size photo's alone.
#[test]
fn the_tone_curves_histogram_measures_the_healed_scan() {
    let (photo, on, off) = large_speckled();
    let histogram = |r: &Recipe| {
        crate::develop::quality::curve_input_histogram(
            &photo,
            &r.checked().unwrap(),
            None,
            512,
            Cancel::NEVER,
        )
        .unwrap()
    };
    assert_ne!(histogram(&on), histogram(&off));
    let healed = {
        let recovered = recovered(&photo);
        let image = cleaned(&recovered, &ON, Cancel::NEVER).unwrap();
        let mut image = (*image).clone();
        image.infrared = Default::default();
        image
    };
    let from_healed = crate::develop::quality::curve_input_histogram(
        &healed,
        &on.checked().unwrap(),
        None,
        512,
        Cancel::NEVER,
    )
    .unwrap();
    assert_eq!(histogram(&on), from_healed);
}

/// A selection model is given the scan healed as the edit asks, as AI Remove is.
#[test]
fn a_selection_model_is_given_the_healed_scan() {
    let (photo, on, off) = large_speckled();
    let input =
        |r: &Recipe| crate::develop::masks::selection_input(&photo, r, Cancel::NEVER).unwrap();
    let (healed, dusty) = (input(&on), input(&off));
    let (w, h) = (healed.width as usize, healed.height as usize);
    let (healed, dusty) = (
        darkness(&healed, w / 2, h / 2, w / 10),
        darkness(&dusty, w / 2, h / 2, w / 10),
    );
    assert!(dusty < 0.9, "the dust shows with the removal off ({dusty})");
    assert!((healed - 1.).abs() < 0.04, "healed to {healed}");
}

/// The healed image holds its pixels as a buffer a render's recovered image shares
/// rather than copies (a rendered file's recovered image is the file itself), and
/// no plane: rendering it, as a range sample does on the interface's thread, makes
/// no second full-size copy and never heals it again.
#[test]
fn the_healed_image_shares_its_pixels_and_has_no_plane() {
    let film = Film::default();
    let photo = film.photo(&[Mark::Speck([100, 80], 4, 0.2)], Plane::Own);
    let healed = cleaned(&recovered(&photo), &ON, Cancel::NEVER).unwrap();
    assert!(
        healed.infrared.plane().is_none(),
        "the healed image keeps the plane"
    );
    let its_recovered = crate::develop::quality::recovered(&healed, Cancel::NEVER).unwrap();
    assert!(
        its_recovered.pixels.shares_buffer(&healed.pixels),
        "a render of the healed image copies its pixels"
    );
}

/// An Object mask's selection on a small part of a scan is rendered from the
/// full-size photo around it, healed as the edit asks.
#[test]
fn an_object_masks_crop_is_given_the_healed_scan() {
    let (photo, on, off) = large_speckled();
    let input = |r: &Recipe| {
        let (rendered, crop) = crate::develop::masks::selection_input_region(
            &photo,
            r,
            crate::develop::masks::SelectionFocus::Viewport([0.45, 0.45, 0.55, 0.55]),
            Cancel::NEVER,
        )
        .unwrap();
        assert!(crop.is_some(), "rendered whole");
        rendered
    };
    let (healed, dusty) = (input(&on), input(&off));
    let (w, h) = (healed.width as usize, healed.height as usize);
    let (healed, dusty) = (
        darkness(&healed, w / 2, h / 2, w / 10),
        darkness(&dusty, w / 2, h / 2, w / 10),
    );
    assert!(dusty < 0.9, "the dust shows with the removal off ({dusty})");
    assert!((healed - 1.).abs() < 0.04, "healed to {healed}");
}

/// A hair or scratch running diagonally across the film, whose bounds are most of
/// the frame, is healed in pieces: the most pixels one window holds stays that of
/// a piece and its margin, not the region's bounds (here 1.1 million pixels), each
/// piece checking for cancellation; and it is healed as a short one is.
#[test]
fn a_long_diagonal_scratch_is_healed_in_bounded_pieces() {
    let film = Film {
        width: 1400,
        height: 1000,
        ..Film::default()
    };
    let (from, to) = ([60, 60], [1340, 940]);
    let photo = film.photo(&[Mark::Line(from, to, 3., 0.3)], Plane::Own);
    let before = recovered(&photo);
    let plane = photo.infrared.plane().unwrap();
    let analysis = mask::analyse(plane, Cancel::NEVER).unwrap();
    let inside = analysis.film.as_ref().unwrap();
    let (w, h) = (film.width, film.height);
    let defects = mask::mask(inside, plane, w, h, ON.threshold());
    let regions = mask::components(&defects, w, h);
    let largest = regions
        .iter()
        .map(|r| (r.bounds[2] - r.bounds[0]) * (r.bounds[3] - r.bounds[1]))
        .max()
        .unwrap();
    assert!(largest > 1_000_000, "the scratch's bounds are {largest} px");
    let mut pixels = before.pixels.to_vec();
    let counts = repair::heal(
        &mut pixels,
        w,
        &defects,
        &inside.inside,
        &regions,
        repair::Space::Rendered,
        1,
        Cancel::NEVER,
    )
    .unwrap();
    assert!(
        counts.largest_window <= 160 * 160,
        "a window of {} px",
        counts.largest_window
    );
    assert_eq!(counts.donor + counts.diffused, regions.len());
    let mut worst = 0f32;
    for t in (2..98).map(|t| t as f32 / 100.) {
        let x = (from[0] as f32 + t * (to[0] - from[0]) as f32).round() as usize;
        let y = (from[1] as f32 + t * (to[1] - from[1]) as f32).round() as usize;
        let got = crate::develop::rendered::rendered_from_scene(pixels[y * w + x]);
        let want = film.clean(x, y);
        worst = worst.max((got[0] / want[0] - 1.).abs());
    }
    assert!(
        worst < 0.05,
        "a healed pixel {worst:.3} from its clean value"
    );
}

/// A dense cluster of scratches, dilated into one solid region larger than a whole
/// region's window, is healed in pieces that each reach the clean film around it:
/// no piece is filled from nothing (black), and every pixel meets the film's level.
#[test]
fn a_dense_cluster_healed_in_pieces_meets_the_film_around_it() {
    let (w, h) = (700, 700);
    let block = 200..500;
    let inside = |i: usize| block.contains(&(i % w)) && block.contains(&(i / w));
    let defects: Vec<bool> = (0..w * h).map(inside).collect();
    let film = vec![true; w * h];
    let mut pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| match inside(i) && i % w % 7 < 3 {
            true => [0.35; 3],
            false => [0.7; 3],
        })
        .collect();
    let regions = mask::components(&defects, w, h);
    assert_eq!(regions.len(), 1);
    let counts = repair::heal(
        &mut pixels,
        w,
        &defects,
        &film,
        &regions,
        repair::Space::Own,
        1,
        Cancel::NEVER,
    )
    .unwrap();
    assert_eq!(counts.unhealed, 0);
    assert!(counts.largest_window <= 640 * 640, "{counts:?}");
    let worst = (0..w * h)
        .filter(|i| inside(*i))
        .map(|i| (pixels[i][0] / 0.7 - 1.).abs())
        .fold(0f32, f32::max);
    assert!(
        worst < 0.05,
        "a healed pixel {worst:.3} from the film's level"
    );
}
