//! The outline of a brush stroke, as Lightroom draws a Remove brush: the edge of
//! everything within the brush radius of the stroke's path, with round ends and
//! corners, traced on a grid with marching squares.

/// Most grid cells across the stroke's bounds, so a long stroke stays cheap to trace.
const MAX_CELLS: f32 = 240.;

/// The outline of the area within `radius` of the path through `points` (screen
/// space), as line segments about `step` points long or longer for large strokes.
/// A brush too thin for the grid gets no outline; the caller draws its path instead.
pub fn outline(points: &[[f32; 2]], radius: f32, step: f32) -> Vec<[[f32; 2]; 2]> {
    if points.is_empty() || radius <= 0. {
        return Vec::new();
    }
    let (mut min, mut max) = (points[0], points[0]);
    for &p in points {
        min = [min[0].min(p[0]), min[1].min(p[1])];
        max = [max[0].max(p[0]), max[1].max(p[1])];
    }
    let pad = radius + 2. * step;
    let min = [min[0] - pad, min[1] - pad];
    let max = [max[0] + pad, max[1] + pad];
    let size = [max[0] - min[0], max[1] - min[1]];
    let step = step.max(size[0].max(size[1]) / MAX_CELLS);
    if radius < step {
        return Vec::new();
    }
    let grid = Grid {
        min,
        step,
        nx: (size[0] / step).ceil() as usize + 1,
        ny: (size[1] / step).ceil() as usize + 1,
    };
    let segments: Vec<([f32; 2], [f32; 2])> = if points.len() == 1 {
        vec![(points[0], points[0])]
    } else {
        points.windows(2).map(|w| (w[0], w[1])).collect()
    };
    let field = grid.distance_field(&segments, radius);
    grid.contour(&field)
}

/// A sampling grid over the stroke, `step` points apart.
struct Grid {
    min: [f32; 2],
    step: f32,
    nx: usize,
    ny: usize,
}
impl Grid {
    fn at(&self, i: usize, j: usize) -> [f32; 2] {
        [
            self.min[0] + i as f32 * self.step,
            self.min[1] + j as f32 * self.step,
        ]
    }
    /// Each grid point's distance to the path, less `radius`: negative inside. The
    /// nearest segment is found by seeding the cells along each segment and passing
    /// nearest segments to neighbours (two raster sweeps), so the work grows with the
    /// grid and the path's length, not with how often the path covers one place.
    fn distance_field(&self, segments: &[([f32; 2], [f32; 2])], radius: f32) -> Vec<f32> {
        let (nx, ny) = (self.nx, self.ny);
        let mut nearest: Vec<Option<usize>> = vec![None; nx * ny];
        let mut dist = vec![f32::INFINITY; nx * ny];
        let mut offer = |i: usize, j: usize, s: usize, nearest: &mut Vec<Option<usize>>| {
            let (a, b) = segments[s];
            let d = distance_to_segment(self.at(i, j), a, b);
            if d < dist[j * nx + i] {
                dist[j * nx + i] = d;
                nearest[j * nx + i] = Some(s);
            }
        };
        for (s, &(a, b)) in segments.iter().enumerate() {
            let ab = sub(b, a);
            let samples = (len(ab) / (0.5 * self.step)).ceil().max(1.) as usize;
            for k in 0..=samples {
                let t = k as f32 / samples as f32;
                let p = [
                    a[0] + ab[0] * t - self.min[0],
                    a[1] + ab[1] * t - self.min[1],
                ];
                let (ci, cj) = ((p[0] / self.step).floor(), (p[1] / self.step).floor());
                for (di, dj) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.)] {
                    let (i, j) = ((ci + di) as usize, (cj + dj) as usize);
                    if i < nx && j < ny {
                        offer(i, j, s, &mut nearest);
                    }
                }
            }
        }
        let neighbours_forward = [(-1, -1), (0, -1), (1, -1), (-1, 0)];
        let neighbours_back = [(1, 1), (0, 1), (-1, 1), (1, 0)];
        let mut sweep = |order: Vec<(usize, usize)>, from: [(isize, isize); 4]| {
            for (i, j) in order {
                for (di, dj) in from {
                    let (ni, nj) = (i as isize + di, j as isize + dj);
                    if ni < 0 || nj < 0 || ni as usize >= nx || nj as usize >= ny {
                        continue;
                    }
                    if let Some(s) = nearest[nj as usize * nx + ni as usize] {
                        offer(i, j, s, &mut nearest);
                    }
                }
            }
        };
        let forward: Vec<(usize, usize)> =
            (0..ny).flat_map(|j| (0..nx).map(move |i| (i, j))).collect();
        let back: Vec<(usize, usize)> = forward.iter().rev().copied().collect();
        sweep(forward, neighbours_forward);
        sweep(back, neighbours_back);
        self.refine(&mut dist, segments, radius);
        dist.iter().map(|d| d - radius).collect()
    }
    /// The sweeps give each point the distance to some segment, which can be more than
    /// the nearest one where a stroke folds back, leaving a point that is inside marked
    /// outside. Only where the inside meets the outside can that show, so those points
    /// are checked against every segment that can reach them (found through buckets a
    /// brush wide, stopping at the first that puts the point inside); each one found
    /// inside has its neighbours checked too, until the edge is where it belongs.
    fn refine(&self, dist: &mut [f32], segments: &[([f32; 2], [f32; 2])], radius: f32) {
        let (nx, ny) = (self.nx, self.ny);
        let bucket = radius.max(8. * self.step);
        let (bx, by) = (
            ((nx as f32 * self.step) / bucket).ceil() as usize + 1,
            ((ny as f32 * self.step) / bucket).ceil() as usize + 1,
        );
        let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); bx * by];
        for (s, &(a, b)) in segments.iter().enumerate() {
            let lo = [
                a[0].min(b[0]) - radius - self.min[0],
                a[1].min(b[1]) - radius - self.min[1],
            ];
            let hi = [
                a[0].max(b[0]) + radius - self.min[0],
                a[1].max(b[1]) + radius - self.min[1],
            ];
            let (i0, j0) = (
                (lo[0] / bucket).floor().max(0.) as usize,
                (lo[1] / bucket).floor().max(0.) as usize,
            );
            let (i1, j1) = (
                ((hi[0] / bucket).floor() as usize).min(bx - 1),
                ((hi[1] / bucket).floor() as usize).min(by - 1),
            );
            for j in j0..=j1 {
                for i in i0..=i1 {
                    buckets[j * bx + i].push(s);
                }
            }
        }
        let outside = |d: f32| d >= radius;
        let mut checked = vec![false; nx * ny];
        let mut queue: Vec<(usize, usize)> = Vec::new();
        for j in 0..ny {
            for i in 0..nx {
                if !outside(dist[j * nx + i]) {
                    continue;
                }
                let next_to_inside =
                    neighbours(i, j, nx, ny).any(|(ni, nj)| !outside(dist[nj * nx + ni]));
                if next_to_inside {
                    checked[j * nx + i] = true;
                    queue.push((i, j));
                }
            }
        }
        while let Some((i, j)) = queue.pop() {
            let p = self.at(i, j);
            let rel = sub(p, self.min);
            let b = ((rel[1] / bucket) as usize).min(by - 1) * bx
                + ((rel[0] / bucket) as usize).min(bx - 1);
            let d = &mut dist[j * nx + i];
            for &s in &buckets[b] {
                let (a, e) = segments[s];
                *d = d.min(distance_to_segment(p, a, e));
                if !outside(*d) {
                    break;
                }
            }
            if !outside(*d) {
                for (ni, nj) in neighbours(i, j, nx, ny) {
                    let k = nj * nx + ni;
                    if !checked[k] && outside(dist[k]) {
                        checked[k] = true;
                        queue.push((ni, nj));
                    }
                }
            }
        }
    }
    /// Marching squares: where the field crosses zero along each cell edge.
    fn contour(&self, field: &[f32]) -> Vec<[[f32; 2]; 2]> {
        let nx = self.nx;
        let mut out = Vec::new();
        let cross = |p: [f32; 2], q: [f32; 2], dp: f32, dq: f32| {
            let t = dp / (dp - dq);
            [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]
        };
        for j in 0..self.ny - 1 {
            for i in 0..nx - 1 {
                // Corners clockwise from the top left; edge k joins corner k to k + 1.
                let corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                let d = corners.map(|(i, j)| field[j * nx + i]);
                let p = corners.map(|(i, j)| self.at(i, j));
                let mut crossings = Vec::with_capacity(4);
                for k in 0..4 {
                    let n = (k + 1) % 4;
                    if (d[k] < 0.) != (d[n] < 0.) && d[k].is_finite() && d[n].is_finite() {
                        crossings.push(cross(p[k], p[n], d[k], d[n]));
                    }
                }
                match crossings.len() {
                    2 => out.push([crossings[0], crossings[1]]),
                    // A saddle: cut off the two corners on the other side from the
                    // cell's centre, so what the centre joins stays joined.
                    4 => {
                        let centre_inside = d.iter().sum::<f32>() < 0.;
                        let corner_0_inside = d[0] < 0.;
                        if centre_inside == corner_0_inside {
                            // Corners 1 and 3 are cut off.
                            out.push([crossings[0], crossings[1]]);
                            out.push([crossings[2], crossings[3]]);
                        } else {
                            // Corners 0 and 2 are cut off.
                            out.push([crossings[3], crossings[0]]);
                            out.push([crossings[1], crossings[2]]);
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

/// The up to eight grid points around `(i, j)`.
fn neighbours(i: usize, j: usize, nx: usize, ny: usize) -> impl Iterator<Item = (usize, usize)> {
    (-1isize..=1)
        .flat_map(|dj| (-1isize..=1).map(move |di| (di, dj)))
        .filter(|&(di, dj)| di != 0 || dj != 0)
        .filter_map(move |(di, dj)| {
            let (ni, nj) = (i as isize + di, j as isize + dj);
            (ni >= 0 && nj >= 0 && (ni as usize) < nx && (nj as usize) < ny)
                .then_some((ni as usize, nj as usize))
        })
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn len_sq(v: [f32; 2]) -> f32 {
    v[0] * v[0] + v[1] * v[1]
}

fn len(v: [f32; 2]) -> f32 {
    len_sq(v).sqrt()
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    len(sub(a, b))
}

fn distance_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let ab = sub(b, a);
    let l2 = len_sq(ab);
    let t = if l2 > 0. {
        let pa = sub(p, a);
        ((pa[0] * ab[0] + pa[1] * ab[1]) / l2).clamp(0., 1.)
    } else {
        0.
    };
    distance(p, [a[0] + ab[0] * t, a[1] + ab[1] * t])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distance_to_path(p: [f32; 2], path: &[[f32; 2]]) -> f32 {
        if path.len() == 1 {
            return distance(p, path[0]);
        }
        path.windows(2)
            .map(|w| distance_to_segment(p, w[0], w[1]))
            .fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn the_outline_follows_the_brush_edge_with_round_corners_and_ends() {
        let r = 20.;
        for path in [
            vec![[100., 100.]],
            vec![[100., 100.], [300., 100.]],
            // A sharp turn, where a wide line draws a miter spike.
            vec![[100., 100.], [200., 300.], [300., 110.]],
            // Doubling back over itself.
            vec![[100., 100.], [300., 100.], [110., 105.]],
        ] {
            let edges = outline(&path, r, 2.);
            assert!(!edges.is_empty());
            for p in edges.iter().flatten() {
                let d = distance_to_path(*p, &path);
                assert!((d - r).abs() < 1., "{p:?} is {d} from the path, not {r}");
            }
        }
    }

    #[test]
    fn a_stroke_folding_back_gets_its_true_edge() {
        let path = [
            [49.86, 464.05],
            [3.52, 224.11],
            [126.01, 30.38],
            [67.08, 274.34],
            [136.93, 58.93],
        ];
        let r = 84.09;
        for p in outline(&path, r, 2.).iter().flatten() {
            let d = distance_to_path(*p, &path);
            assert!((d - r).abs() < 1., "{p:?} is {d} from the path, not {r}");
        }
    }

    #[test]
    fn a_brush_thinner_than_the_grid_has_no_outline_to_draw() {
        assert!(outline(&[[0., 0.], [50., 0.]], 1., 2.).is_empty());
    }

    #[test]
    fn a_dense_scribble_takes_work_bounded_by_the_grid() {
        // Back and forth 4096 times over one place with a wide brush: still quick
        // even when `rawmakase-app` is built unoptimized (`opt-level = 0`), while
        // a quadratic sweep over grid × segments would take tens of seconds.
        let path: Vec<[f32; 2]> = (0..4096)
            .map(|k| [if k % 2 == 0 { 100. } else { 400. }, 100. + (k % 7) as f32])
            .collect();
        let started = std::time::Instant::now();
        let edges = outline(&path, 250., 2.);
        assert!(!edges.is_empty());
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "took {elapsed:?}"
        );
    }

    #[test]
    fn two_strokes_touching_diagonally_stay_one_shape() {
        // Two dots overlapping corner to corner, in both diagonal directions.
        for (a, b) in [([100., 100.], [127., 127.]), ([127., 100.], [100., 127.])] {
            let edges = outline(&[a, b], 20., 2.);
            let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            // No edge crosses the middle of the joined shape.
            assert!(edges.iter().flatten().all(|p| distance(*p, mid) > 5.));
        }
    }

    #[test]
    fn a_stroke_inside_another_part_leaves_no_inner_edge() {
        // Back and forth along one line: one outline around both passes.
        let path = [[100., 100.], [200., 100.], [105., 100.]];
        let edges = outline(&path, 20., 2.);
        assert!(
            edges
                .iter()
                .flatten()
                .all(|p| distance_to_path(*p, &path) > 19.)
        );
    }
}
