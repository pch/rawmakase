//! Auto Crop: the largest rectangle, of any aspect, that the frames cover
//! wholly, as the panorama's starting crop. It is found on a grid of cells
//! (a cell is open when any of its pixels is uncovered), row by row as the
//! largest rectangle under a histogram of how many covered cells stand above
//! each column (a stack of rising bars), so it never reaches an uncovered
//! pixel and loses at most a cell to that rounding.

/// The largest rectangle of cells `open` (row by row, `w` wide, `h` high)
/// leaves closed: its left, top, width and height in cells. `None` when every
/// cell is open.
pub(crate) fn largest(open: &[bool], w: usize, h: usize) -> Option<[usize; 4]> {
    let mut heights = vec![0usize; w];
    let mut best: Option<([usize; 4], usize)> = None;
    for y in 0..h {
        for x in 0..w {
            heights[x] = if open[y * w + x] { 0 } else { heights[x] + 1 };
        }
        // The largest rectangle under the bars, its bottom on row y: each bar
        // reaches left and right while the bars are at least as tall.
        let mut stack: Vec<usize> = Vec::new();
        for x in 0..=w {
            let height = if x < w { heights[x] } else { 0 };
            while let Some(&top) = stack.last() {
                if heights[top] <= height {
                    break;
                }
                stack.pop();
                let left = stack.last().map_or(0, |&l| l + 1);
                let (bar, width) = (heights[top], x - left);
                let area = bar * width;
                if area > 0 && best.is_none_or(|(_, a)| area > a) {
                    best = Some(([left, y + 1 - bar, width, bar], area));
                }
            }
            stack.push(x);
        }
    }
    best.map(|(r, _)| r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_closed_rectangle() {
        // . . . . .
        // . # # # .
        // # # # # .
        // . # # # #
        let rows = [".....", ".###.", "####.", ".####"];
        let open: Vec<bool> = rows
            .iter()
            .flat_map(|r| r.chars().map(|c| c == '.'))
            .collect();
        assert_eq!(largest(&open, 5, 4), Some([1, 1, 3, 3]));
    }

    #[test]
    fn a_wide_strip_beats_a_tall_one() {
        let rows = ["#.....", "#.....", "######", "#....."];
        let open: Vec<bool> = rows
            .iter()
            .flat_map(|r| r.chars().map(|c| c == '.'))
            .collect();
        assert_eq!(largest(&open, 6, 4), Some([0, 2, 6, 1]));
    }

    #[test]
    fn nothing_closed_is_no_crop() {
        assert_eq!(largest(&[true; 6], 3, 2), None);
    }
}
