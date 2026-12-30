//! Square windows, small components and doubling, as `cv2` does them. Nothing outside the picture ever wins.

/// Whether the cells are a picture of that width at all.
fn whole(width: usize, cells: usize) -> Option<()> {
    (cells != 0 && cells.checked_rem(width) == Some(0)).then_some(())
}

fn pick<T: Copy>(best: &mut [T], other: &[T], better: &impl Fn(T, T) -> bool) {
    for (best, &other) in best.iter_mut().zip(other) {
        *best = if better(other, *best) { other } else { *best };
    }
}

/// What is left of every `side` by `side` window when `better(a, b)` lets `a` replace `b`: the rows first, then the columns.
fn window<T: Copy>(width: usize, cells: &[T], side: usize, better: impl Fn(T, T) -> bool) -> Option<Vec<T>> {
    whole(width, cells.len())?;
    let reach = side >> 1;
    let mut flat = cells.to_vec();
    for (best, row) in flat.chunks_exact_mut(width).zip(cells.chunks_exact(width)) {
        for away in 1..=reach {
            pick(best, row.get(away..).unwrap_or_default(), &better);
            pick(best.get_mut(away..).unwrap_or_default(), row, &better);
        }
    }
    let mut out = flat.clone();
    for (y, best) in out.chunks_exact_mut(width).enumerate() {
        for row in flat.chunks_exact(width).take(y.saturating_add(reach).saturating_add(1)).skip(y.saturating_sub(reach)) {
            pick(best, row, &better);
        }
    }
    Some(out)
}

/// `cv2.dilate` with a square of ones of an odd side.
pub fn dilate<T: Copy + PartialOrd>(width: usize, cells: &[T], side: usize) -> Option<Vec<T>> {
    window(width, cells, side, |a, b| a > b)
}

/// `cv2.erode` with a square of ones of an odd side.
pub fn erode<T: Copy + PartialOrd>(width: usize, cells: &[T], side: usize) -> Option<Vec<T>> {
    window(width, cells, side, |a, b| a < b)
}

/// `cv2.morphologyEx` with `MORPH_OPEN`.
pub fn open(width: usize, cells: &[u8], side: usize) -> Option<Vec<u8>> {
    dilate(width, &erode(width, cells, side)?, side)
}

/// The pixels of the mask whose piece, joined along edges only, has fewer than `least` of them.
pub fn specks(width: usize, mask: &[bool], least: usize) -> Option<Vec<bool>> {
    whole(width, mask.len())?;
    let mut out = vec![false; mask.len()];
    let mut open = mask.to_vec();
    let mut piece = Vec::new();
    for start in 0..mask.len() {
        piece.clear();
        if std::mem::take(open.get_mut(start)?) {
            piece.push(start);
        }
        let mut at = 0;
        while let Some(&k) = piece.get(at) {
            at = at.checked_add(1)?;
            let x = k.checked_rem(width)?;
            let left = if x == 0 { None } else { k.checked_sub(1) };
            let right = k.checked_add(1).filter(|k| !k.is_multiple_of(width));
            for next in [left, right, k.checked_sub(width), k.checked_add(width)].into_iter().flatten() {
                if open.get_mut(next).is_some_and(std::mem::take) {
                    piece.push(next);
                }
            }
        }
        if piece.len() < least {
            for &k in &piece {
                *out.get_mut(k)? = true;
            }
        }
    }
    Some(out)
}

/// `cv2.resize` to twice the size with `INTER_NEAREST`.
pub fn double(width: usize, cells: &[u8]) -> Option<Vec<u8>> {
    whole(width, cells.len())?;
    let mut out = Vec::with_capacity(cells.len().checked_mul(4)?);
    for row in cells.chunks_exact(width) {
        for _ in 0..2 {
            out.extend(row.iter().flat_map(|&cell| [cell; 2]));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_square_on_a_picture_that_is_not() {
        let mut cells = [0_u8; 15];
        cells[7] = 9;
        assert_eq!(dilate(5, &cells, 3).unwrap(), [0, 9, 9, 9, 0, 0, 9, 9, 9, 0, 0, 9, 9, 9, 0]);
        assert_eq!(erode(5, &cells, 3), Some(vec![0; 15]));
        assert_eq!(dilate::<u8>(0, &[], 3), None);
    }

    #[test]
    fn corners_do_not_join_specks() {
        let mask = [true, false, false, false, true, true];
        assert_eq!(specks(3, &mask, 2), Some(vec![true, false, false, false, false, false]));
    }
}
