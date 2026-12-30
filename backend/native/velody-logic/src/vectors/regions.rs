//! Region topology and edge prices for `tools/stage/vectors/regions.py`.

use super::moments::{error, model};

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

/// No edge at all: dearer than every other.
const NOTHING: (f64, usize) = (f64::INFINITY, usize::MAX);

/// The regions and the price of joining two of them. An edge without length is gone; it leaves the lists when they are read.
struct Mesh<'a> {
    sums: &'a mut [Sums],
    residual: Vec<f64>,
    edges: Vec<Border>,
    costs: Vec<f64>,
    beside: Vec<Vec<usize>>,
    /// The cheapest edge of every region and its price; of equal prices the first edge wins.
    best: Vec<(f64, usize)>,
}

impl<'a> Mesh<'a> {
    fn new(sums: &'a mut [Sums], edges: Vec<Border>) -> Option<Self> {
        let residual = sums.iter().map(|r| model(r).map(|fit| fit[11])).collect::<Option<_>>()?;
        let (mut beside, mut best) = (vec![Vec::new(); sums.len()], vec![NOTHING; sums.len()]);
        for (e, &Border(a, b, _)) in edges.iter().enumerate() {
            beside.get_mut(a)?.push(e);
            beside.get_mut(b)?.push(e);
        }
        let mut mesh = Self { sums, residual, costs: vec![0.0; edges.len()], edges, beside, best: Vec::new() };
        for e in 0..mesh.edges.len() {
            let cost = mesh.price(e)?;
            let Border(a, b, _) = *mesh.edges.get(e)?;
            for i in [a, b] {
                let choice = best.get_mut(i)?;
                if (cost, e) < *choice {
                    *choice = (cost, e);
                }
            }
        }
        mesh.best = best;
        Some(mesh)
    }

    fn there(&self, e: usize) -> bool {
        self.edges.get(e).is_some_and(|edge| edge.2 > 0.0)
    }

    /// What is lost for every pixel of an edge that goes.
    fn price(&mut self, e: usize) -> Option<f64> {
        let Border(a, b, length) = *self.edges.get(e)?;
        let cost = (error(self.sums.get(a)?, self.sums.get(b)?)? - self.residual.get(a)? - self.residual.get(b)?) / length;
        *self.costs.get_mut(e)? = cost;
        cost.is_finite().then_some(cost)
    }

    /// Asks all edges of a region for the cheapest.
    fn look(&mut self, i: usize) -> Option<()> {
        let mut own = std::mem::take(self.beside.get_mut(i)?);
        own.retain(|&e| self.there(e));
        let mut best = NOTHING;
        for &e in &own {
            let choice = (*self.costs.get(e)?, e);
            if choice < best {
                best = choice;
            }
        }
        *self.best.get_mut(i)? = best;
        *self.beside.get_mut(i)? = own;
        Some(())
    }

    /// `j` becomes a part of `i`.
    fn join(&mut self, i: usize, j: usize) -> Option<()> {
        let other = *self.sums.get(j)?;
        let row = self.sums.get_mut(i)?;
        for (a, b) in row.iter_mut().zip(other) {
            *a += b;
        }
        *self.residual.get_mut(i)? = model(row)?[11];
        let mut edges = std::mem::take(self.beside.get_mut(j)?);
        self.beside.get_mut(i)?.append(&mut edges);
        Some(())
    }

    /// Gives the edges of `i` their new ends and makes one of those that lead to the same region: the first of them. Returns
    /// how many are gone. `first` is empty before and after.
    fn rename(&mut self, i: usize, root: &[usize], first: &mut [usize]) -> Option<usize> {
        let mut gone = 0_usize;
        let mut twins = Vec::new();
        let mut own = std::mem::take(self.beside.get_mut(i)?);
        for &e in &own {
            let edge = self.edges.get_mut(e)?;
            if edge.2 <= 0.0 {
                continue;
            }
            let (a, b) = (*root.get(edge.0)?, *root.get(edge.1)?);
            if a == b {
                edge.2 = 0.0;
                gone = gone.checked_add(1)?;
                continue;
            }
            (edge.0, edge.1) = (a.min(b), a.max(b));
            let to = first.get_mut(if a == i { b } else { a })?;
            if *to == usize::MAX {
                *to = e;
            } else {
                twins.extend([(a.max(b), a.min(b), *to), (a.max(b), a.min(b), e)]);
            }
        }
        own.retain(|&e| self.there(e));
        for &e in &own {
            let Border(a, b, _) = *self.edges.get(e)?;
            *first.get_mut(if a == i { b } else { a })? = usize::MAX;
        }
        if !twins.is_empty() {
            // The lengths are added in the order of the edges.
            twins.sort_unstable();
            twins.dedup();
            let mut kept = *twins.first()?;
            for &twin in twins.iter().skip(1) {
                if (twin.0, twin.1) == (kept.0, kept.1) {
                    let length = std::mem::take(&mut self.edges.get_mut(twin.2)?.2);
                    self.edges.get_mut(kept.2)?.2 += length;
                    gone = gone.checked_add(1)?;
                } else {
                    kept = twin;
                }
            }
            own.retain(|&e| self.there(e));
        }
        *self.beside.get_mut(i)? = own;
        Some(gone)
    }

    /// New prices for all edges of a region that has grown. A region at the other end looks around only when its best edge is
    /// gone or has become dearer.
    fn refresh(&mut self, i: usize) -> Option<()> {
        let own = std::mem::take(self.beside.get_mut(i)?);
        let mut best = NOTHING;
        for &e in &own {
            let choice = (self.price(e)?, e);
            if choice < best {
                best = choice;
            }
            let Border(a, b, _) = *self.edges.get(e)?;
            let k = if a == i { b } else { a };
            let old = *self.best.get(k)?;
            if !self.there(old.1) || (old.1 == e && choice.0 > old.0) {
                self.look(k)?;
            } else if choice < old {
                *self.best.get_mut(k)? = choice;
            }
        }
        *self.best.get_mut(i)? = best;
        *self.beside.get_mut(i)? = own;
        Some(())
    }
}

/// Only mutual cheapest neighbours can join in a round. Retain the smaller label and update its sums. The outcome is that of
/// asking every edge again in every round.
pub fn merge(sums: &mut [Sums], edges: Vec<Border>, floor: f64, shapes: usize) -> Option<Vec<usize>> {
    let n = sums.len();
    let mut price = floor / 256.0;
    if !(price.is_finite() && price > 0.0)
        || edges.iter().any(|&Border(i, j, length)| i >= j || j >= n || !length.is_finite() || length <= 0.0)
    {
        return None;
    }
    let mut root: Vec<_> = (0..n).collect();
    let mut live = root.clone();
    let mut left = edges.len();
    let mut mesh = Mesh::new(sums, edges)?;
    let mut first = vec![usize::MAX; n];
    let mut joined = Vec::new();
    while left > 0 {
        for &i in &live {
            let &(cost, e) = mesh.best.get(i)?;
            if cost < price {
                let &Border(a, b, _) = mesh.edges.get(e)?;
                if a == i && mesh.best.get(b)?.1 == e {
                    joined.push((i, b));
                }
            }
        }
        if joined.is_empty() {
            // Until a pair can be afforded, only the price changes.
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
        for &(i, j) in &joined {
            mesh.join(i, j)?;
            *root.get_mut(j)? = i;
        }
        live.retain(|&i| root.get(i) == Some(&i));
        for &(i, _) in &joined {
            left = left.checked_sub(mesh.rename(i, &root, &mut first)?)?;
        }
        for (i, _) in joined.drain(..) {
            mesh.refresh(i)?;
        }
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
    let same = |k: Option<usize>| k.and_then(|k| cells.get(k)).is_none_or(|&r| r == me);
    let left = if x == 0 { None } else { centre.checked_sub(1) };
    let right = centre.checked_add(1).filter(|k| !k.is_multiple_of(width));
    if same(left) && same(right) && same(centre.checked_sub(width)) && same(centre.checked_add(width)) {
        return Some(me);
    }
    let mut seen = [(0usize, 0.0); 8];
    let mut used = 0;
    let mut around = 0.0;
    let h = cells.len().checked_div(width)?;
    for j in y.saturating_sub(1)..y.saturating_add(2).min(h) {
        for i in x.saturating_sub(1)..x.saturating_add(2).min(width) {
            if (i, j) == at {
                continue;
            }
            let r = *cells.get(j.checked_mul(width)?.checked_add(i)?)?;
            let near = if j == y || i == x { 1.0 } else { 0.7 };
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
