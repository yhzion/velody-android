//! Region topology and edge prices for `tools/stage/vectors/regions.py`.

use super::moments::{error, model};
use std::collections::HashMap;

type Sums = [f64; 16];

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Border(pub usize, pub usize, pub f64);

fn height(width: usize, cells: &[usize], n: usize) -> Option<usize> {
    cells.len().checked_div(width).filter(|&h| h != 0 && cells.len().is_multiple_of(width) && n <= cells.len())
}

/// First occurrence decides the new label, not the old number or the area.
pub fn compact(cells: &mut [usize], n: usize) -> Option<Vec<usize>> {
    if n > cells.len() {
        return None;
    }
    let mut names = vec![usize::MAX; n];
    let mut kept = Vec::with_capacity(n);
    for label in cells {
        let name = names.get_mut(*label)?;
        if *name == usize::MAX {
            *name = kept.len();
            kept.push(*label);
        }
        *label = *name;
    }
    Some(kept)
}

/// Top, bottom, left, right with exclusive ends. A covered region keeps the empty sentinel.
pub fn boxes(width: usize, cells: &[usize], n: usize) -> Option<Vec<[usize; 4]>> {
    height(width, cells, n)?;
    let mut bounds = vec![[1 << 30, 0, 1 << 30, 0]; n];
    for (y, row) in cells.chunks_exact(width).enumerate() {
        for (x, &label) in row.iter().enumerate() {
            let [top, bottom, left, right] = bounds.get_mut(label)?;
            *top = y.min(*top);
            *bottom = y.checked_add(1)?.max(*bottom);
            *left = x.min(*left);
            *right = x.checked_add(1)?.max(*right);
        }
    }
    Some(bounds)
}

/// The slot order decides which equal-price edge wins in `merge`.
pub fn borders(width: usize, cells: &[usize], owners: &[i32]) -> Option<Vec<Border>> {
    let n = owners.len();
    height(width, cells, n)?;
    let size = n.checked_mul(8)?.checked_add(64)?.checked_next_power_of_two()?;
    let mask = size.checked_sub(1)?;
    let mut table: Vec<Option<Border>> = vec![None; size];
    for (k, &a) in cells.iter().enumerate() {
        let owner = owners.get(a)?;
        let next = k.checked_add(1)?;
        let right = if next.is_multiple_of(width) { None } else { cells.get(next) };
        for &b in [right, cells.get(k.checked_add(width)?)].into_iter().flatten() {
            if a == b || owners.get(b)? != owner {
                continue;
            }
            let (i, j) = (a.min(b), a.max(b));
            let key = u64::try_from(i.checked_mul(n)?.checked_add(j)?).ok()?;
            let hash = key.wrapping_mul(0x009E_3779_B97F_4A7C) >> 20;
            let mut slot = usize::try_from(hash & u64::try_from(mask).ok()?).ok()?;
            let first = slot;
            while let Some(Border(x, y, _)) = *table.get(slot)? {
                if (x, y) == (i, j) {
                    break;
                }
                slot = slot.checked_add(1)? & mask;
                if slot == first {
                    return None;
                }
            }
            table.get_mut(slot)?.get_or_insert(Border(i, j, 0.0)).2 += 1.0;
        }
    }
    Some(table.into_iter().flatten().collect())
}

fn coalesce(edges: &mut Vec<Border>, parents: &[usize], fresh: &mut [bool], costs: &mut [f64]) -> Option<()> {
    let mut slots = HashMap::with_capacity(edges.len());
    let mut kept = 0;
    for e in 0..edges.len() {
        let Border(a, b, length) = *edges.get(e)?;
        let (a, b) = (*parents.get(a)?, *parents.get(b)?);
        if a == b {
            continue;
        }
        let pair = (a.min(b), a.max(b));
        if let Some(&previous) = slots.get(&pair) {
            let edge: &mut Border = edges.get_mut(previous)?;
            edge.2 += length;
            *fresh.get_mut(pair.0)? = true;
        } else {
            slots.insert(pair, kept);
            *edges.get_mut(kept)? = Border(pair.0, pair.1, length);
            *costs.get_mut(kept)? = *costs.get(e)?;
            kept = kept.checked_add(1)?;
        }
    }
    edges.truncate(kept);
    Some(())
}

/// Only mutual cheapest neighbours can join in a round. Retain the smaller label and update its sums.
pub fn merge(sums: &mut [Sums], mut edges: Vec<Border>, floor: f64, shapes: usize) -> Option<Vec<usize>> {
    let n = sums.len();
    let mut price = floor / 256.0;
    if !(price.is_finite() && price > 0.0)
        || edges.iter().any(|&Border(i, j, length)| i >= j || j >= n || !length.is_finite() || length <= 0.0)
    {
        return None;
    }
    let mut root: Vec<_> = (0..n).collect();
    let mut live = root.clone();
    let mut residual: Vec<_> = sums.iter().map(|r| model(r).map(|fit| fit[11])).collect::<Option<_>>()?;
    let mut fresh = vec![true; n];
    let mut best = vec![(f64::INFINITY, 0); n];
    let mut costs = vec![0.0; edges.len()];
    while !edges.is_empty() {
        for &i in &live {
            *best.get_mut(i)? = (f64::INFINITY, i);
        }
        for (&Border(a, b, length), cost) in edges.iter().zip(&mut costs) {
            if *fresh.get(a)? || *fresh.get(b)? {
                *cost = (error(sums.get(a)?, sums.get(b)?)? - residual.get(a)? - residual.get(b)?) / length;
                if !cost.is_finite() {
                    return None;
                }
            }
            for (i, j) in [(a, b), (b, a)] {
                let choice = best.get_mut(i)?;
                if *cost < choice.0 {
                    *choice = (*cost, j);
                }
            }
        }
        let mut joined = false;
        for &i in &live {
            let &(cost, j) = best.get(i)?;
            let take = cost < price && j > i && best.get(j)?.1 == i;
            *fresh.get_mut(i)? = take;
            if take {
                let other = *sums.get(j)?;
                let row = sums.get_mut(i)?;
                for (a, b) in row.iter_mut().zip(other) {
                    *a += b;
                }
                *residual.get_mut(i)? = model(row)?[11];
                *root.get_mut(j)? = i;
                joined = true;
            }
        }
        if !joined {
            if price >= floor && live.len() <= shapes {
                break;
            }
            let next = price * if price < floor { 1.5 } else { 1.15 };
            if next <= price {
                return None;
            }
            price = next;
            continue;
        }
        live.retain(|&i| root.get(i) == Some(&i));
        coalesce(&mut edges, &root, &mut fresh, &mut costs)?;
    }
    for i in 0..n {
        let parent = *root.get(i)?;
        *root.get_mut(i)? = *root.get(parent)?;
    }
    Some(root)
}

fn replacement(
    width: usize,
    cells: &[usize],
    owners: &[i32],
    fits: &[[f64; 12]],
    at: (usize, usize),
    lab: [f32; 3],
    pull: f64,
) -> Option<usize> {
    let (x, y) = at;
    let centre = y.checked_mul(width)?.checked_add(x)?;
    let me = *cells.get(centre)?;
    if *owners.get(me)? < 0 {
        return Some(me);
    }
    let mut seen = [(0usize, 0.0); 8];
    let mut used = 0;
    let mut around = 0.0;
    let mut border = false;
    let h = cells.len().checked_div(width)?;
    for j in y.saturating_sub(1)..y.saturating_add(2).min(h) {
        for i in x.saturating_sub(1)..x.saturating_add(2).min(width) {
            if (i, j) == at {
                continue;
            }
            let r = *cells.get(j.checked_mul(width)?.checked_add(i)?)?;
            let side = j == y || i == x;
            border |= side && r != me;
            let near = if side { 1.0 } else { 0.7 };
            around += near;
            if *owners.get(r)? < 0 {
                continue;
            }
            if let Some((_, cost)) = seen.get_mut(..used)?.iter_mut().find(|(label, _)| *label == r) {
                *cost -= near;
            } else {
                *seen.get_mut(used)? = (r, -near);
                used = used.checked_add(1)?;
            }
        }
    }
    if !border {
        return Some(me);
    }
    let (mut best, mut to) = (1e30, me);
    for &(r, cost) in seen.get(..used)? {
        let fit = fits.get(r)?;
        let (dx, dy) = (x as f64 - fit[0], y as f64 - fit[1]);
        let mut d = 0.0;
        for (k, c) in lab.into_iter().enumerate() {
            let delta = fit.get(k.checked_add(2)?)? + fit.get(k.checked_add(5)?)? * dx + fit.get(k.checked_add(8)?)? * dy - f64::from(c);
            d += delta * delta;
        }
        let total = d.min(900.0) + pull * (cost + around);
        if total < best {
            (best, to) = (total, r);
        }
    }
    Some(to)
}

/// Scan in place: a moved pixel influences the next one, but not the fitted colour planes.
pub fn tidy(width: usize, cells: &mut [usize], owners: &[i32], sums: &[Sums], lab: &[[f32; 3]], pull: f64, rounds: usize) -> Option<()> {
    height(width, cells, owners.len())?;
    if lab.len() != cells.len() || owners.len() != sums.len() {
        return None;
    }
    let fits: Vec<_> = sums.iter().map(model).collect::<Option<_>>()?;
    for _ in 0..rounds {
        let mut moved = 0usize;
        for (k, &colour) in lab.iter().enumerate() {
            let at = (k.checked_rem(width)?, k.checked_div(width)?);
            let label = replacement(width, cells, owners, &fits, at, colour, pull)?;
            let slot = cells.get_mut(k)?;
            if *slot != label {
                *slot = label;
                moved = moved.checked_add(1)?;
            }
        }
        if moved.saturating_mul(2000) < cells.len() {
            break;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vectors::moments::moments;

    #[test]
    fn a_removed_region_leaves_a_gap_in_the_old_names_only() {
        let mut pixels = [3, 3, 1, 0, 1, 3];
        assert_eq!(compact(&mut pixels, 4), Some(vec![3, 1, 0]));
        assert_eq!(pixels, [0, 0, 1, 2, 1, 0]);
        assert_eq!(boxes(3, &pixels, 3), Some(vec![[0, 2, 0, 3], [0, 2, 1, 3], [1, 2, 0, 1]]));
    }

    #[test]
    fn nearest_colours_cannot_cross_an_ownership_boundary() {
        let mut pixels = [0, 0, 1, 2];
        let owners = [0, 0, -1];
        let lab = [[5.0; 3]; 4];
        let mut sums = moments(4, &pixels, 3, &lab).unwrap();
        let edges = borders(4, &pixels, &owners).unwrap();
        assert_eq!(edges, vec![Border(0, 1, 1.0)]);
        assert_eq!(merge(&mut sums, edges, 45.0, 1), Some(vec![0, 0, 2]));
        assert_eq!(sums[0][0], 3.0);
        tidy(4, &mut pixels, &owners, &sums, &lab, 45.0, 1).unwrap();
        assert_eq!(pixels, [0, 0, 0, 2]);
    }
}
