use super::Cfa;
use crate::demosaic::PATTERN;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// A spike six stops below sensor white can still show up in lifted shadows.
/// At high ISO the surrounding noise sets a higher threshold.
const FLOOR: f32 = 1. / 64.;

/// Repair isolated bright photosites on the signed [`Cfa`] before white balance,
/// clipping decisions and demosaicing. Read the original throughout: one repair must not
/// make a nearby sample look isolated. Leave the two-pixel border alone.
pub(super) fn suppress(cfa: &mut Cfa, cancel: Cancel<'_>) -> anyhow::Result<()> {
    let (w, h) = (cfa.width as usize, cfa.height as usize);
    if w < 5 || h < 5 {
        return Ok(());
    }
    let source = &*cfa;
    let repairs: Vec<_> = (2..h - 2)
        .into_par_iter()
        .take_any_while(|_| !cancel.is_cancelled())
        .flat_map_iter(|y| {
            (2..w - 2).filter_map(move |x| replacement(source, x, y).map(|v| (y * w + x, v)))
        })
        .collect();
    cancel.check("Development cancelled")?;
    for (i, value) in repairs {
        cfa.data[i] = value;
    }
    Ok(())
}

fn replacement(cfa: &Cfa, x: usize, y: usize) -> Option<f32> {
    let w = cfa.width as usize;
    let i = y * w + x;
    let peak = cfa.data[i];
    if peak <= FLOOR || !peak.is_finite() {
        return None;
    }
    // Stars and sharp edges can have support in another color. Require two
    // stops of separation from every neighbor, counting noise of either sign.
    // Most daylight samples fail on the first of the four nearest neighbors.
    let quiet = |v: f32| v.abs() < peak * 0.25;
    for j in [i - 1, i + 1, i - w, i + w] {
        if !quiet(cfa.data[j]) {
            return None;
        }
    }
    let color = |x: usize, y: usize| cfa.pattern[(y % PATTERN) * PATTERN + x % PATTERN];
    let channel = color(x, y);
    let mut same = [0f32; 24];
    let mut n = 0;
    for row in y - 2..=y + 2 {
        for col in x - 2..=x + 2 {
            if col == x && row == y {
                continue;
            }
            let v = cfa.data[row * w + col];
            if !quiet(v) {
                return None;
            }
            if color(col, row) == channel {
                same[n] = v;
                n += 1;
            }
        }
    }
    if n == 0 {
        return None;
    }
    // Keep the median signed, as the demosaic keeps noise below black.
    same[..n].sort_unstable_by(f32::total_cmp);
    Some(same[(n - 1) / 2].midpoint(same[n / 2]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAYER: [[u8; 2]; 2] = [[0, 1], [1, 2]];
    const XTRANS: [[u8; 6]; 6] = [
        [1, 1, 0, 1, 1, 2],
        [1, 1, 2, 1, 1, 0],
        [2, 0, 1, 0, 2, 1],
        [1, 1, 2, 1, 1, 0],
        [1, 1, 0, 1, 1, 2],
        [0, 2, 1, 2, 0, 1],
    ];

    fn mosaic<const N: usize>(tile: [[u8; N]; N], size: usize) -> Cfa {
        let color = |x: usize, y: usize| tile[y % N][x % N];
        Cfa {
            width: size as u32,
            height: size as u32,
            pattern: std::array::from_fn(|i| color(i % PATTERN, i / PATTERN)),
            data: (0..size * size)
                .map(|i| [-0.002, 0.003, 0.005][color(i % size, i / size) as usize])
                .collect(),
        }
    }

    #[test]
    fn isolated_spikes_take_their_own_color_at_every_phase() {
        for mut cfa in [mosaic(BAYER, 43), mosaic(XTRANS, 43)] {
            let clean = cfa.data.clone();
            // Seven steps visit each phase of both patterns without overlapping windows.
            for y in (3..43).step_by(7) {
                for x in (3..43).step_by(7) {
                    cfa.data[y * 43 + x] = if x < 20 { 0.03 } else { 1. };
                }
            }
            suppress(&mut cfa, Cancel::NEVER).unwrap();
            assert_eq!(cfa.data, clean);
        }
    }

    #[test]
    fn the_median_keeps_below_black_noise_signed() {
        let mut cfa = mosaic(BAYER, 5);
        for (i, v) in [0, 2, 4, 10, 14, 20, 22, 24]
            .into_iter()
            .zip([-9., -7., -4., -3., -1., 2., 5., 20.])
        {
            cfa.data[i] = v / 1024.;
        }
        cfa.data[12] = 0.5;
        suppress(&mut cfa, Cancel::NEVER).unwrap();
        assert_eq!(cfa.data[12], -2. / 1024.);
    }

    #[test]
    fn a_weak_spike_must_still_clear_the_noise_floor() {
        let mut cfa = mosaic(BAYER, 9);
        cfa.data.fill(0.001);
        cfa.data[2 * 9 + 2] = 1. / 64.;
        cfa.data[6 * 9 + 6] = 0.02;
        suppress(&mut cfa, Cancel::NEVER).unwrap();
        assert_eq!(cfa.data[2 * 9 + 2], 1. / 64.);
        assert_eq!(cfa.data[6 * 9 + 6], 0.001);
    }

    #[test]
    fn stars_edges_and_shadow_noise_survive() {
        let mut cfa = mosaic(BAYER, 25);
        let mut set = |x: usize, y: usize, v| cfa.data[y * 25 + x] = v;
        set(4, 4, 0.07);
        set(5, 4, 0.03);
        set(12, 4, 1.);
        set(13, 5, 0.25);
        set(20, 4, 0.6);
        set(22, 6, 0.4);
        for x in 2..23 {
            set(x, 12, if x % 2 == 0 { 0.7 } else { 0.01 });
        }
        set(12, 20, -0.1);
        set(20, 20, 0.04);
        set(20, 19, -0.012);
        set(1, 1, 1.);
        let original = cfa.data.clone();
        suppress(&mut cfa, Cancel::NEVER).unwrap();
        assert_eq!(cfa.data, original);
    }

    #[test]
    fn cancellation_leaves_the_mosaic_untouched() {
        let mut cfa = mosaic(BAYER, 5);
        cfa.data[12] = 1.;
        let original = cfa.data.clone();
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        let error = suppress(&mut cfa, Cancel::new(&cancelled)).unwrap_err();
        assert!(error.is::<rawmakase_cancel::Cancelled>());
        assert_eq!(cfa.data, original);
    }

    #[test]
    fn a_mosaic_smaller_than_the_window_is_unchanged() {
        for size in 1..5 {
            let mut cfa = mosaic(BAYER, size);
            cfa.data[size * size / 2] = 1.;
            let original = cfa.data.clone();
            suppress(&mut cfa, Cancel::NEVER).unwrap();
            assert_eq!(cfa.data, original);
        }
    }

    #[test]
    fn a_non_finite_peak_or_neighbor_rules_out_a_repair() {
        for value in [f32::NAN, f32::INFINITY] {
            for i in [12, 11, 0] {
                let mut cfa = mosaic(BAYER, 5);
                cfa.data[12] = 1.;
                cfa.data[i] = value;
                let peak = cfa.data[12];
                suppress(&mut cfa, Cancel::NEVER).unwrap();
                assert_eq!(cfa.data[12].to_bits(), peak.to_bits());
            }
        }
    }

    #[test]
    fn a_repair_does_not_expose_a_second_peak() {
        let mut cfa = mosaic(BAYER, 7);
        cfa.data[24] = 0.8;
        cfa.data[25] = 0.04;
        suppress(&mut cfa, Cancel::NEVER).unwrap();
        assert_eq!(cfa.data[24], 0.005);
        assert_eq!(cfa.data[25], 0.04);
    }
}
