//! `cv2.distanceTransformWithLabels` with `DIST_L2`, the 5 by 5 mask and one label per free pixel.

/// The steps of the mask as OpenCV has them, in 1/65536: 1, 1.4 and 2.1969.
const SIDE: u32 = 65_536;
const DIAGONAL: u32 = 91_750;
const KNIGHT: u32 = 143_976;
const FAR: u32 = u32::MAX >> 2;

/// How far the nearest free pixel is, and which one it is.
type Cell = (u32, u32);

/// One pass from the first row to the last. A cell asks the neighbours it has passed, two rows and two columns away at most,
/// in the order in which OpenCV asks them: the first of equals wins. What is no farther than `skip` stays.
fn pass(across: usize, cells: &mut [Cell], skip: u32) {
    let mut rows = cells.chunks_exact_mut(across);
    let (Some(mut second), Some(mut first)) = (rows.next(), rows.next()) else { return };
    for row in rows {
        let mut left = (FAR, 0);
        let near = second.array_windows::<5>().zip(first.array_windows::<5>());
        for (cell, (&[_, a, _, b, _], &[c, d, e, f, g])) in row.iter_mut().skip(2).zip(near) {
            if cell.0 > skip {
                let steps = [(a, KNIGHT), (b, KNIGHT), (c, KNIGHT), (d, DIAGONAL), (e, SIDE), (f, DIAGONAL), (g, KNIGHT), (left, SIDE)];
                for ((far, from), step) in steps {
                    let far = far.saturating_add(step);
                    if far < cell.0 {
                        *cell = (far, from);
                    }
                }
            }
            left = *cell;
        }
        (second, first) = (first, row);
    }
}

/// For every pixel the free pixel that is nearest to it, as a flat index; `None` when nothing is free.
pub fn nearest(width: usize, blocked: &[bool]) -> Option<Vec<usize>> {
    if blocked.len().checked_rem(width)? != 0 || !blocked.contains(&false) {
        return None;
    }
    // Two cells on every side that are too far away for anyone.
    let across = width.checked_add(4)?;
    let rim = across.checked_mul(2)?;
    let mut cells: Vec<Cell> = Vec::with_capacity(blocked.len().checked_div(width)?.checked_add(4)?.checked_mul(across)?);
    cells.resize(rim, (FAR, 0));
    let mut k = 0_u32;
    for row in blocked.chunks_exact(width) {
        cells.extend([(FAR, 0); 2]);
        for &blocked in row {
            cells.push((if blocked { FAR } else { 0 }, k));
            k = k.checked_add(1)?;
        }
        cells.extend([(FAR, 0); 2]);
    }
    cells.resize(cells.len().checked_add(rim)?, (FAR, 0));
    pass(across, &mut cells, 0);
    // The way back is the same way seen from the last pixel.
    cells.reverse();
    pass(across, &mut cells, SIDE);
    cells.reverse();
    let rows = cells.chunks_exact(across).skip(2).take(blocked.len().checked_div(width)?);
    rows.flat_map(|row| row.iter().skip(2).take(width)).map(|&(_, from)| usize::try_from(from).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_run_is_shared_between_its_ends() {
        assert_eq!(nearest(5, &[false, true, true, true, false]), Some(vec![0, 0, 0, 4, 4]));
        assert_eq!(nearest(2, &[true; 4]), None);
    }
}
