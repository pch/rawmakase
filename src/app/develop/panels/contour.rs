//! Contour lines of a density on a square grid, for drawing one distribution
//! over another as a map draws heights: the vectorscope's reference photo, as
//! lines around where its colors lie, over the edit's trace.
//!
//! The grid's samples sit at its cells' centres, so a point `[x, y]` on a line
//! is in cells from the grid's top left: `[0.5, 0.5]` is the first cell's
//! centre.

/// The lines along which the `n`-square `grid` crosses `level`, by marching
/// squares, each joined end to end into one polyline. A level that isn't
/// finite has no line. Outside the grid counts
/// as empty, so every line closes; a closed line repeats its first point last.
pub(super) fn isolines(grid: &[f32], n: usize, level: f32) -> Vec<Vec<[f32; 2]>> {
    if !level.is_finite() {
        return Vec::new();
    }
    // The grid padded by an empty sample each side, so a shape touching the
    // edge still closes.
    let at = |x: isize, y: isize| -> f32 {
        if x < 0 || y < 0 || x >= n as isize || y >= n as isize {
            0.
        } else {
            grid[y as usize * n + x as usize]
        }
    };
    // Where `level` crosses between two samples, by linear interpolation.
    let cross = |a: f32, b: f32| ((level - a) / (b - a)).clamp(0., 1.);
    // Each crossing is named by its edge: the sample it starts at and whether it
    // runs right (0) or down (1), so two squares sharing an edge share its point.
    type Edge = (isize, isize, u8);
    let mut segments: Vec<(Edge, Edge)> = Vec::new();
    for y in -1..n as isize {
        for x in -1..n as isize {
            let (tl, tr, br, bl) = (at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1));
            let case = usize::from(tl >= level) << 3
                | usize::from(tr >= level) << 2
                | usize::from(br >= level) << 1
                | usize::from(bl >= level);
            let (top, right, bottom, left) = ((x, y, 0), (x + 1, y, 1), (x, y + 1, 0), (x, y, 1));
            // A saddle is joined through the middle when the square's centre is
            // inside, apart when it is outside.
            let centre_in = (tl + tr + br + bl) / 4. >= level;
            match case {
                0 | 15 => {}
                1 | 14 => segments.push((left, bottom)),
                2 | 13 => segments.push((bottom, right)),
                3 | 12 => segments.push((left, right)),
                4 | 11 => segments.push((top, right)),
                6 | 9 => segments.push((top, bottom)),
                7 | 8 => segments.push((left, top)),
                5 if centre_in => {
                    segments.push((left, top));
                    segments.push((bottom, right));
                }
                5 => {
                    segments.push((top, right));
                    segments.push((left, bottom));
                }
                10 if centre_in => {
                    segments.push((top, right));
                    segments.push((left, bottom));
                }
                10 => {
                    segments.push((left, top));
                    segments.push((bottom, right));
                }
                _ => unreachable!("four bits"),
            }
        }
    }
    let point = |(x, y, down): Edge| -> [f32; 2] {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        if down == 0 {
            [fx + cross(at(x, y), at(x + 1, y)), fy]
        } else {
            [fx, fy + cross(at(x, y), at(x, y + 1))]
        }
    };
    // Join the segments by their shared edges: every crossing has two segments
    // through it, as every line closes.
    let mut by_edge: std::collections::HashMap<Edge, Vec<usize>> =
        std::collections::HashMap::with_capacity(segments.len() * 2);
    for (i, (a, b)) in segments.iter().enumerate() {
        by_edge.entry(*a).or_default().push(i);
        by_edge.entry(*b).or_default().push(i);
    }
    let mut used = vec![false; segments.len()];
    let mut lines = Vec::new();
    for start in 0..segments.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let (first, mut end) = segments[start];
        let mut line = vec![point(first), point(end)];
        while end != first {
            let Some(&next) = by_edge[&end].iter().find(|&&i| !used[i]) else {
                break;
            };
            used[next] = true;
            let (a, b) = segments[next];
            end = if a == end { b } else { a };
            line.push(point(end));
        }
        lines.push(line);
    }
    lines
}

/// The area a closed `line` encloses, in square cells, whichever way it runs.
pub(super) fn area(line: &[[f32; 2]]) -> f32 {
    let twice: f32 = line
        .windows(2)
        .map(|pair| pair[0][0] * pair[1][1] - pair[1][0] * pair[0][1])
        .sum();
    twice.abs() / 2.
}

/// `line` rounded by Chaikin's corner cutting, `times` over: each corner
/// replaced by two points a quarter of the way along its sides, so the grid's
/// small steps turn into a smooth curve. A closed line (its first point
/// repeated last) stays closed.
pub(super) fn rounded(mut line: Vec<[f32; 2]>, times: usize) -> Vec<[f32; 2]> {
    let closed = line.len() > 2 && line.first() == line.last();
    for _ in 0..times {
        if line.len() < 3 {
            break;
        }
        let mut out = Vec::with_capacity(line.len() * 2);
        if !closed {
            out.push(line[0]);
        }
        for pair in line.windows(2) {
            let ([ax, ay], [bx, by]) = (pair[0], pair[1]);
            out.push([0.75 * ax + 0.25 * bx, 0.75 * ay + 0.25 * by]);
            out.push([0.25 * ax + 0.75 * bx, 0.25 * ay + 0.75 * by]);
        }
        if closed {
            out.push(out[0]);
        } else {
            out.push(*line.last().expect("three points or more"));
        }
        line = out;
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A round bump's contour is one closed ring around its centre, at the
    /// radius where the bump falls to the level.
    #[test]
    fn a_bump_has_one_closed_ring() {
        let n = 32;
        let grid: Vec<f32> = (0..n * n)
            .map(|i| {
                let (x, y) = ((i % n) as f32 + 0.5 - 16., (i / n) as f32 + 0.5 - 16.);
                (8. - (x * x + y * y).sqrt()).max(0.)
            })
            .collect();
        let lines = isolines(&grid, n, 3.);
        assert_eq!(lines.len(), 1);
        let ring = &lines[0];
        assert_eq!(ring.first(), ring.last(), "closed");
        let disc = std::f32::consts::PI * 25.;
        assert!((area(ring) - disc).abs() < 0.05 * disc, "{}", area(ring));
        for [x, y] in ring {
            let r = ((x - 16.).powi(2) + (y - 16.).powi(2)).sqrt();
            assert!((r - 5.).abs() < 0.3, "{r}");
        }
        // Rounded, it stays closed and near the same circle.
        let round = rounded(ring.clone(), 2);
        assert_eq!(round.first(), round.last());
        assert!(round.len() > ring.len());
    }

    /// A shape touching the grid's edge still closes, and two apart make two
    /// lines.
    #[test]
    fn shapes_at_the_edge_close_and_apart_stay_apart() {
        let n = 8;
        let mut grid = vec![0f32; n * n];
        grid[0] = 1.;
        grid[n * n - 1] = 1.;
        let lines = isolines(&grid, n, 0.5);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.first() == l.last()));
    }
}
