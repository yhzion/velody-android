//! First regions from `tools/stage/vectors/regions.py`, on a row-major Lab grid.

use super::hands;

/// Height of a row-major grid, or `None` when the shape is not a nonempty rectangle.
fn grid_height(width: usize, pixels: usize) -> Option<usize> {
    pixels.checked_div(width).filter(|&height| height != 0 && pixels.is_multiple_of(width))
}

/// Flat row-major index of `(y, x)`, or `None` on overflow.
fn flat(width: usize, y: usize, x: usize) -> Option<usize> {
    y.checked_mul(width)?.checked_add(x)
}

/// Each round copies the calmest colour and its edge strength from the previous round.
/// A tie keeps the centre if possible, otherwise the first minimum in scan order.
pub fn purify(width: usize, lab: &mut [[f32; 3]], change: &mut [f32], rounds: usize) -> Option<()> {
    let height = grid_height(width, lab.len())?;
    if change.len() != lab.len() {
        return None;
    }
    if rounds == 0 {
        return Some(());
    }
    let mut old = lab.to_vec();
    let mut calm = change.to_vec();
    let mut from = vec![0; lab.len()];
    for round in 0..rounds {
        if round != 0 {
            old.copy_from_slice(lab);
            calm.copy_from_slice(change);
        }
        let calmest = |y: usize, x: usize| {
            let mut best = flat(width, y, x).and_then(|centre| Some((centre, *calm.get(centre)?)))?;
            for j in y.saturating_sub(1)..y.saturating_add(2).min(height) {
                for i in x.saturating_sub(1)..x.saturating_add(2).min(width) {
                    let index = flat(width, j, i)?;
                    let value = *calm.get(index)?;
                    if value < best.1 {
                        best = (index, value);
                    }
                }
            }
            Some(best.0)
        };
        hands::rows(width, &mut from, |first, from| {
            for (y, from) in from.chunks_exact_mut(width).enumerate() {
                for (x, from) in from.iter_mut().enumerate() {
                    // no index is as large as the picture's length
                    *from = calmest(first.saturating_add(y), x).unwrap_or(usize::MAX);
                }
            }
        });
        for ((lab, change), &from) in lab.iter_mut().zip(&mut *change).zip(&from) {
            (*lab, *change) = (*old.get(from)?, *calm.get(from)?);
        }
    }
    Some(())
}

/// Root of `index` with path halving, as in the original `find`.
fn find(root: &mut [usize], mut index: usize) -> Option<usize> {
    while *root.get(index)? != index {
        let parent = *root.get(index)?;
        let grandparent = *root.get(parent)?;
        *root.get_mut(index)? = grandparent;
        index = grandparent;
    }
    Some(index)
}

/// Join similar left and upper neighbours, numbering regions by first appearance.
pub fn flood(width: usize, lab: &[[f32; 3]], near2: f64) -> Option<(Vec<usize>, usize)> {
    let height = grid_height(width, lab.len())?;
    let total = height.checked_mul(width)?;
    let mut root: Vec<usize> = (0..total).collect();
    for y in 0..height {
        for x in 0..width {
            let current = flat(width, y, x)?;
            let neighbours = [x.checked_sub(1).and_then(|left| flat(width, y, left)), y.checked_sub(1).and_then(|up| flat(width, up, x))];
            for neighbour in neighbours.into_iter().flatten() {
                let here = lab.get(current)?;
                let other = lab.get(neighbour)?;
                let mut d = 0.0_f64;
                for (a, b) in here.iter().zip(other) {
                    let diff = a - b;
                    d += f64::from(diff * diff);
                }
                if d <= near2 {
                    let a = find(&mut root, current)?;
                    let b = find(&mut root, neighbour)?;
                    if a != b {
                        *root.get_mut(a.max(b))? = a.min(b);
                    }
                }
            }
        }
    }
    // A parent always precedes its children, so it has its final label when they reach it.
    let mut count = 0_usize;
    for index in 0..total {
        let parent = *root.get(index)?;
        let label = if parent == index {
            let label = count;
            count = count.checked_add(1)?;
            label
        } else {
            *root.get(parent)?
        };
        *root.get_mut(index)? = label;
    }
    Some((root, count))
}

#[cfg(test)]
mod tests {
    use super::{flood, purify};

    #[test]
    fn purify_one_row_takes_calmest_neighbour() {
        let mut lab = [[0.0, 0.0, 0.0], [10.0, 20.0, 30.0], [40.0, 50.0, 60.0]];
        let mut change = [3.0, 1.0, 2.0];
        assert_eq!(purify(3, &mut lab, &mut change, 1), Some(()));
        assert_eq!(lab, [[10.0, 20.0, 30.0]; 3]);
        assert_eq!(change, [1.0, 1.0, 1.0]);
    }

    #[test]
    fn purify_one_column_takes_calmest_neighbour() {
        let mut lab = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0], [7.0, 8.0, 9.0]];
        let mut change = [2.0, 0.5, 1.0];
        assert_eq!(purify(1, &mut lab, &mut change, 1), Some(()));
        assert_eq!(lab, [[4.0, 5.0, 6.0]; 3]);
        assert_eq!(change, [0.5, 0.5, 0.5]);
    }

    #[test]
    fn purify_tie_keeps_first_scanned_and_self_on_equal() {
        // Middle sees two neighbours tied at 1.0: the left one is scanned
        // first and wins; the right pixel ties its own change, so it stays.
        let mut lab = [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0]];
        let mut change = [1.0, 5.0, 1.0];
        assert_eq!(purify(3, &mut lab, &mut change, 1), Some(()));
        assert_eq!(lab[1], [1.0, 0.0, 0.0]);
        assert_eq!(lab[2], [3.0, 0.0, 0.0]);
        assert_eq!(change, [1.0, 1.0, 1.0]);
    }

    #[test]
    fn purify_zero_rounds_and_invalid_shapes() {
        let mut lab = [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]];
        let mut change = [2.0, 1.0];
        assert_eq!(purify(2, &mut lab, &mut change, 0), Some(()));
        assert_eq!(lab, [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]);
        assert_eq!(purify(0, &mut lab, &mut change, 1), None);
        assert_eq!(purify(3, &mut lab, &mut change, 1), None);
        assert_eq!(purify(2, &mut lab, &mut [1.0], 1), None);
        let mut empty: Vec<[f32; 3]> = Vec::new();
        let mut empty_change: Vec<f32> = Vec::new();
        assert_eq!(purify(1, &mut empty, &mut empty_change, 1), None);
    }

    #[test]
    fn flood_equality_threshold_joins() {
        // Squared distance 3^2 + 4^2 = 25.0 exactly.
        let lab = [[0.0, 0.0, 0.0], [3.0, 4.0, 0.0]];
        assert_eq!(flood(2, &lab, 25.0), Some((vec![0, 0], 1)));
        assert_eq!(flood(2, &lab, 24.999), Some((vec![0, 1], 2)));
    }

    #[test]
    fn flood_one_row_chain_and_first_appearance_names() {
        let lab = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 0.0, 0.0]];
        assert_eq!(flood(4, &lab, 1.0), Some((vec![0, 0, 0, 0], 1)));
        // Equal colours not adjacent stay apart, numbered in scan order.
        let lab = [[0.0, 0.0, 0.0], [9.0, 9.0, 9.0], [0.0, 0.0, 0.0]];
        assert_eq!(flood(3, &lab, 1.0), Some((vec![0, 1, 2], 3)));
    }

    #[test]
    fn flood_one_column_and_single_pixel() {
        let lab = [[5.0, 5.0, 5.0], [5.0, 5.0, 5.0], [6.0, 5.0, 5.0]];
        assert_eq!(flood(1, &lab, 1.0), Some((vec![0, 0, 0], 1)));
        assert_eq!(flood(1, &lab, 0.5), Some((vec![0, 0, 1], 2)));
        assert_eq!(flood(1, &[[1.0, 2.0, 3.0]], 0.0), Some((vec![0], 1)));
    }

    #[test]
    fn flood_two_by_two_joins_left_and_up() {
        let lab = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]];
        assert_eq!(flood(2, &lab, 1.0), Some((vec![0, 0, 0, 0], 1)));
        assert_eq!(flood(2, &lab, 0.5), Some((vec![0, 1, 2, 3], 4)));
    }

    #[test]
    fn flood_invalid_shapes() {
        assert_eq!(flood(0, &[[1.0, 2.0, 3.0]], 1.0), None);
        assert_eq!(flood(2, &[[1.0, 2.0, 3.0]], 1.0), None);
        assert_eq!(flood(1, &[], 1.0), None);
    }
}
