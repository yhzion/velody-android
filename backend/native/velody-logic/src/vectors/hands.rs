//! Work on one picture that several threads share. What comes out does not depend on who did it.

use std::sync::atomic::{AtomicUsize, Ordering};

/// More would stand in each other's way: the service makes three drawings at a time.
const HANDS: usize = 4;
/// Values below which a thread costs more than it saves.
const FEW: usize = 1 << 15;

/// Fills `out`, which has rows of `row` values. `fill` is given the number of a row and the rows from there on that it is to fill.
pub(super) fn rows<T: Send>(row: usize, out: &mut [T], fill: impl Fn(usize, &mut [T]) + Sync) {
    let each = out.len().checked_div(row).unwrap_or(0).div_ceil(HANDS);
    let size = each.saturating_mul(row);
    if size == 0 || out.len() < FEW {
        fill(0, out);
        return;
    }
    std::thread::scope(|scope| {
        for (n, part) in out.chunks_mut(size).enumerate() {
            let fill = &fill;
            scope.spawn(move || fill(n.saturating_mul(each), part));
        }
    });
}

/// What `make` says of every one of `all`, in their order; none if it fails for one. The first ones should be the longest.
pub(super) fn each<T: Sync, R: Send>(all: &[T], make: impl Fn(usize, &T) -> Option<R> + Sync) -> Option<Vec<R>> {
    if all.len() < 2 {
        return all.iter().enumerate().map(|(n, one)| make(n, one)).collect();
    }
    let next = AtomicUsize::new(0);
    let work = || {
        let turns = std::iter::repeat_with(|| next.fetch_add(1, Ordering::Relaxed));
        turns.map_while(|n| Some((n, make(n, all.get(n)?)))).collect::<Vec<_>>()
    };
    let mut made = std::thread::scope(|scope| {
        let others: Vec<_> = (1..HANDS.min(all.len())).map(|_| scope.spawn(work)).collect();
        let mut made = work();
        for other in others {
            made.extend(other.join().ok()?);
        }
        Some(made)
    })?;
    made.sort_unstable_by_key(|(n, _)| *n);
    made.into_iter().map(|(_, one)| one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_filled_once_and_told_its_number() {
        for high in [0, 1, 3, 4, 5, 9, 4099] {
            let mut out = vec![0_usize; 11 * high];
            rows(11, &mut out, |first, part| {
                for (n, row) in part.as_chunks_mut::<11>().0.iter_mut().enumerate() {
                    row.iter_mut().for_each(|cell| *cell += first + n + 1);
                }
            });
            assert!(out.as_chunks::<11>().0.iter().enumerate().all(|(n, row)| row.iter().all(|&cell| cell == n + 1)), "{high}");
        }
    }

    #[test]
    fn answers_keep_their_order_and_one_failure_fails_all() {
        let all: Vec<usize> = (0..500).rev().collect();
        assert_eq!(each(&all, |n, &one| Some((n, one * 2))), Some((0..500).map(|n| (n, (499 - n) * 2)).collect()));
        assert_eq!(each(&all, |_, &one| (one != 77).then_some(one)), None);
        assert_eq!(each(&[] as &[u8], |_, &one| Some(one)), Some(vec![]));
    }
}
