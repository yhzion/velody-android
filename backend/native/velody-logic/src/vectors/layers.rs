//! What belongs to which part of a picture, and what stands before what (`tools/stage/vectors/tracer.py`).

use super::cv::contours::hull_mask;
use super::cv::distance::nearest;
use super::cv::morph::{dilate, erode, open, specks};
use super::disc::Disc;
use super::regions::borders;
use crate::py::num;
use crate::py::text;
use crate::series;

type Sums = [f64; 16];

/// A named thing in the picture and the pixels it claims.
pub struct Part<'a> {
    pub name: &'a str,
    pub mask: &'a [bool],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    pub names: Vec<String>,
    pub label: String,
    pub index: usize,
    pub count: usize,
    pub parent: Option<usize>,
    pub depth: f64,
    /// Left, top, right and bottom.
    pub frame: [usize; 4],
}

impl Layer {
    pub(super) fn new(names: Vec<String>, label: String, parent: Option<usize>) -> Self {
        Self { names, label, count: 1, parent, ..Self::default() }
    }
}

/// A name as it may stand in an SVG id.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in text::lower(name).chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let short = out.trim_end_matches('-').len();
    out.truncate(short);
    if out.is_empty() { "part".to_owned() } else { out }
}

fn count(mask: impl IntoIterator<Item = bool>) -> usize {
    mask.into_iter().filter(|&on| on).count()
}

/// Every `step`th cell of every `step`th row, from `from` on.
fn sparse<T: Copy>(width: usize, cells: &[T], from: usize, step: usize) -> Vec<T> {
    cells.chunks_exact(width).skip(from).step_by(step).flat_map(|row| row.iter().skip(from).step_by(step).copied()).collect()
}

/// Which part every pixel belongs to: the smallest one that claims it. Things within things become their children.
pub fn arrange(width: usize, pixels: usize, parts: &[Part]) -> Option<(Vec<Layer>, Vec<usize>)> {
    let mut layers = vec![Layer::new(Vec::new(), String::new(), None)];
    let mut small: Vec<(Vec<bool>, usize)> = Vec::new();
    let mut place = vec![0; pixels];
    let mut order: Vec<_> = parts.iter().map(|part| (count(part.mask.iter().copied()), part)).collect();
    order.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    for (_, part) in order {
        if part.mask.len() != pixels {
            return None;
        }
        let coarse = sparse(width, part.mask, 1, 3);
        let area = count(coarse.iter().copied());
        if area < 4 {
            continue;
        }
        let name = slug(part.name);
        let shared: Vec<usize> = small.iter().map(|(other, _)| count(other.iter().zip(&coarse).map(|(a, b)| *a && *b))).collect();
        let twin = shared.iter().zip(&small).position(|(&shared, &(_, size))| shared as f64 > 0.8 * size as f64);
        if let Some(twin) = twin {
            // two words for one thing
            let names = &mut layers.get_mut(twin.saturating_add(1))?.names;
            if !names.contains(&name) {
                names.push(name);
            }
            continue;
        }
        let parent = shared.iter().rposition(|&shared| shared as f64 > 0.85 * area as f64).map(|k| k.saturating_add(1));
        for (at, _) in place.iter_mut().zip(part.mask).filter(|(_, on)| **on) {
            *at = layers.len();
        }
        layers.push(Layer::new(vec![name.clone()], name, parent));
        small.push((coarse, area));
    }
    Some((layers, place))
}

/// The first of the largest.
fn most(values: &[usize]) -> usize {
    values.iter().enumerate().rev().max_by_key(|(_, value)| **value).map_or(0, |(k, _)| k)
}

/// Moves the borders of parts onto the edges of the picture, and cuts a region only where a part truly divides it. Returns
/// the regions and the layer of each.
pub fn settle(width: usize, first: &[usize], n: usize, place: &[usize], layers: usize, cutout: bool) -> Option<(Vec<usize>, Vec<i32>)> {
    let size = n.checked_mul(layers)?;
    let deep = dilate(width, place, 7)?.into_iter().zip(erode(width, place, 7)?).map(|(high, low)| high == low);
    let pair: Vec<usize> =
        first.iter().zip(place).map(|(first, layer)| first.checked_mul(layers)?.checked_add(*layer)).collect::<Option<_>>()?;
    let (mut all, mut calm) = (vec![0_usize; size], vec![0_usize; size]);
    for (&pair, deep) in pair.iter().zip(deep) {
        let cell = all.get_mut(pair)?;
        *cell = cell.saturating_add(1);
        let cell = calm.get_mut(pair)?;
        *cell = cell.saturating_add(usize::from(deep));
    }
    let empty = layers.checked_sub(1)?;
    let mut names = vec![0_usize; size];
    let mut owners = Vec::new();
    for (names, (all, calm)) in names.chunks_exact_mut(layers).zip(all.chunks_exact(layers).zip(calm.chunks_exact(layers))) {
        let mut main = most(all);
        let mut stays: Vec<bool> = calm.iter().map(|&n| n >= 24).collect();
        *stays.get_mut(main)? = true;
        if cutout {
            // the outline of a cut-out is known exactly
            let inside = all.get(..empty)?;
            if main == empty {
                main = most(inside);
            }
            *stays.get_mut(empty)? = *all.get(empty)? > 0;
            *stays.get_mut(main)? |= inside.iter().any(|&n| n > 0);
        }
        let before = owners.len();
        for (layer, _) in stays.iter().enumerate().filter(|(_, stays)| **stays) {
            owners.push(i32::try_from(layer).ok()?);
        }
        let rank = |layer: usize| before.checked_add(count(stays.get(..layer)?.iter().copied()));
        for (layer, name) in names.iter_mut().enumerate() {
            *name = rank(if *stays.get(layer)? { layer } else { main })?;
        }
    }
    let regions = pair.iter().map(|&pair| names.get(pair).copied()).collect::<Option<_>>()?;
    Some((regions, owners))
}

/// Every pixel of the hole goes to the nearest region outside it.
pub fn fill(width: usize, regions: &mut [usize], hole: &[bool]) -> Option<()> {
    let from = nearest(width, hole)?;
    let old = regions.to_vec();
    for ((region, _), from) in regions.iter_mut().zip(hole).zip(from).filter(|((_, hole), _)| **hole) {
        *region = *old.get(from)?;
    }
    Some(())
}

/// Specks of one part inside another belong to what surrounds them, and so do the thin rims that nobody named.
pub fn absorb(width: usize, regions: &mut [usize], owners: &[i32], least: usize) -> Option<()> {
    let place: Vec<i32> = regions.iter().map(|&region| owners.get(region).copied()).collect::<Option<_>>()?;
    let mut speck = vec![false; place.len()];
    let mut layers = place.clone();
    layers.sort_unstable();
    layers.dedup();
    for layer in layers {
        let mask: Vec<bool> = place.iter().map(|&at| at == layer).collect();
        for (speck, small) in speck.iter_mut().zip(specks(width, &mask, least)?) {
            *speck |= small;
        }
    }
    let rest: Vec<u8> = place.iter().map(|&at| u8::from(at == 0)).collect();
    for ((speck, rest), open) in speck.iter_mut().zip(&rest).zip(open(width, &rest, 9)?) {
        *speck |= *rest != 0 && open == 0;
    }
    if speck.contains(&true) && speck.contains(&false) {
        fill(width, regions, &speck)?;
    }
    Some(())
}

/// A small region that clings to a part and looks like nothing in its own layer is a piece of that part: a rim, the tip of an
/// ear. What does look like its layer is a view through the part, and stays. -2 is a crumb of nothing.
pub fn reclaim(width: usize, regions: &[usize], owners: &[i32], sums: &[Sums], least: usize) -> Option<Vec<i32>> {
    let least = least as f64;
    let colours: Vec<[f64; 3]> = sums.iter().map(|&[n, _, _, _, _, _, l, a, b, ..]| [l / n, a / n, b / n]).collect();
    let mut beside: Vec<Vec<(usize, f64)>> = vec![Vec::new(); owners.len()];
    for edge in borders(width, regions, &vec![0; owners.len()])? {
        beside.get_mut(edge.0)?.push((edge.1, edge.2));
        beside.get_mut(edge.1)?.push((edge.0, edge.2));
    }
    let mut out = owners.to_vec();
    for (((out, beside), colour), (&owner, sums_r)) in out.iter_mut().zip(&beside).zip(&colours).zip(owners.iter().zip(sums)) {
        let [size, ..] = *sums_r;
        if size >= least || owner < 0 {
            continue;
        }
        let like = |other: &[f64; 3]| series::norm(series::sub(*other, *colour)) < 10.0;
        let kin = owners.iter().zip(sums).zip(&colours).any(|((&o, &[n, ..]), other)| o == owner && n >= least && like(other));
        if kin {
            continue;
        }
        let mut shared: Vec<f64> = Vec::new();
        for &(other, length) in beside {
            // the empty place is -1
            let slot = usize::try_from(owners.get(other)?.checked_add(1)?).ok()?;
            if shared.len() <= slot {
                shared.resize(slot.checked_add(1)?, 0.0);
            }
            *shared.get_mut(slot)? += length;
        }
        let own = usize::try_from(owner.checked_add(1)?).ok()?;
        for (slot, length) in shared.iter_mut().enumerate() {
            if slot < 2 || slot == own {
                *length = 0.0; // neither the empty place nor what nobody named
            }
        }
        let around = beside.iter().fold(0.0, |sum, (_, length)| sum + length);
        let best = series::argmax(&shared)?;
        if *shared.get(best)? > 0.35 * around {
            *out = i32::try_from(best).ok()?.checked_sub(1)?;
        } else if owner == 0 && size < least / 6.0 {
            *out = -2;
        }
    }
    Some(out)
}

/// Back to front. What reaches around another thing or cannot complete its disc lies behind; otherwise the nearer thing is in
/// front. `place` is the layer of every pixel, -1 where the picture is empty.
pub fn stack(width: usize, layers: &[Layer], place: &[i32], near: &[f32], discs: &[(usize, Disc)]) -> Option<Vec<usize>> {
    let id = |layer: usize| i32::try_from(layer).ok();
    let small = sparse(width, place, 4, 8);
    let depth = sparse(width, near, 4, 8);
    let across = width.saturating_sub(4).div_ceil(8);
    let (mut ids, mut lost) = (Vec::new(), Vec::new());
    for (k, _) in layers.iter().enumerate().filter(|(_, layer)| layer.parent.is_none()) {
        if small.contains(&id(k)?) { ids.push(k) } else { lost.push(k) }
    }
    let mut order = Vec::with_capacity(layers.len());
    if ids.is_empty() {
        return Some(lost);
    }
    let down = small.len().checked_div(across)?;
    let mut shapes = Vec::with_capacity(ids.len());
    for &layer in &ids {
        let layer = id(layer)?;
        let mask: Vec<u8> = small.iter().map(|&at| u8::from(at == layer)).collect();
        let hull = hull_mask(across, down, &mask)?;
        let wide = dilate(across, &mask, 5)?;
        let size = mask.iter().map(|&on| f32::from(on)).sum::<f32>();
        let far = num::to_f32(mask.iter().zip(&depth).filter(|(on, _)| **on != 0).map(|(_, &d)| f64::from(d)).sum()) / size;
        shapes.push((mask, hull, wide, size, far));
    }
    // front[a][b] > 0: b is in front of a.
    let both = |a: &[u8], b: &[u8]| num::to_f32(a.iter().zip(b).filter(|(a, b)| **a != 0 && **b != 0).count() as f64);
    let level = |mask: &[u8], wide: &[u8], touch: f32| {
        let sum: f64 = mask.iter().zip(wide).zip(&depth).filter(|((a, b), _)| **a != 0 && **b != 0).map(|(_, &d)| f64::from(d)).sum();
        num::to_f32(sum) / touch.max(1.0)
    };
    let mut front = vec![vec![0.0_f32; ids.len()]; ids.len()];
    for (a, row) in shapes.iter().zip(&mut front) {
        for (b, cell) in shapes.iter().zip(row) {
            let (ab, ba) = (both(&a.0, &b.2), both(&b.0, &a.2));
            if ab != 0.0 && ba != 0.0 {
                let reach = both(&a.1, &b.0) / b.3 - both(&b.1, &a.0) / a.3;
                *cell = reach + 2.0 * (level(&b.0, &a.2, ba) - level(&a.0, &b.2, ab));
            }
        }
    }
    for &(layer, [x, y, r]) in discs {
        let Some(at) = ids.iter().position(|&k| k == layer) else { continue };
        let layer = id(layer)?;
        let mut covered = vec![0_usize; ids.len()];
        for (v, row) in small.chunks_exact(across).enumerate() {
            for (u, &owner) in row.iter().enumerate() {
                let (px, py) = ((u as f64).mul_add(8.0, 4.0), (v as f64).mul_add(8.0, 4.0));
                if owner == layer || (px - x).hypot(py - y) >= 0.95 * r {
                    continue;
                }
                if let Some(k) = ids.iter().position(|&k| id(k) == Some(owner))
                    && let Some(n) = covered.get_mut(k)
                {
                    *n = n.saturating_add(1);
                }
            }
        }
        for (k, &n) in covered.iter().enumerate().skip(1) {
            if n as f64 > 0.01 * std::f64::consts::PI * (r / 8.0) * (r / 8.0) {
                *front.get_mut(at)?.get_mut(k)? = 1.0;
                *front.get_mut(k)?.get_mut(at)? = -1.0;
            }
        }
    }
    let mut left: Vec<usize> = (0..ids.len()).collect();
    // The farthest of those that nothing left must lie behind; in a circle, the least contradicted one.
    while !left.is_empty() {
        let mut best: Option<(usize, f64, f32)> = None;
        for (slot, &k) in left.iter().enumerate() {
            let against = left.iter().filter_map(|&l| front.get(l)?.get(k)).fold(0.0_f32, |high, &x| high.max(x));
            let key = (f64::from(against) - 0.03).max(0.0);
            let far = shapes.get(k)?.4;
            if best.is_none_or(|(_, low, near)| key < low || (key == low && far < near)) {
                best = Some((slot, key, far));
            }
        }
        order.push(*ids.get(left.remove(best?.0))?);
    }
    order.extend(lost);

    let mut sizes = vec![0_usize; layers.len()];
    for &at in place {
        if let Some(n) = usize::try_from(at).ok().and_then(|at| sizes.get_mut(at)) {
            *n = n.saturating_add(1);
        }
    }
    // Every layer is followed by its children, the largest first.
    let mut full = Vec::with_capacity(layers.len());
    let mut waiting: Vec<usize> = order.into_iter().rev().collect();
    while let Some(k) = waiting.pop() {
        full.push(k);
        let mut children: Vec<usize> = layers.iter().enumerate().filter(|(_, layer)| layer.parent == Some(k)).map(|(j, _)| j).collect();
        children.sort_by_key(|&j| std::cmp::Reverse(sizes.get(j).copied()));
        waiting.extend(children.into_iter().rev());
    }
    Some(full)
}

/// Continues what surrounds a part into the place where the part is, in the picture of regions. `frame` holds the first and
/// last row and the first and last column of the part.
pub fn uncover(
    width: usize,
    regions: &mut [usize],
    gone: &[bool],
    frame: [usize; 4],
    discs: &[(usize, Disc)],
    reach: &mut [[usize; 4]],
    broad: &[bool],
) -> Option<()> {
    let [top, bottom, left, right] = frame;
    let (y0, x0) = (top.saturating_sub(2), left.saturating_sub(2));
    let height = regions.len().checked_div(width)?;
    let (y1, x1) = (bottom.saturating_add(2).min(height), right.saturating_add(2).min(width));
    let across = x1.checked_sub(x0).filter(|&n| n > 0)?;
    let mut view = Vec::with_capacity(across.checked_mul(y1.checked_sub(y0)?)?);
    for row in regions.chunks_exact(width).take(y1).skip(y0) {
        view.extend_from_slice(row.get(x0..x1)?);
    }
    let flags = |of: &[bool]| view.iter().map(|&region| of.get(region).copied()).collect::<Option<Vec<bool>>>();
    let hole = flags(gone)?;
    if !hole.contains(&true) || !hole.contains(&false) {
        return Some(());
    }
    // a sliver does not spread
    let mut unknown: Vec<bool> = hole.iter().zip(flags(broad)?).map(|(hole, broad)| *hole || !broad).collect();
    if !unknown.contains(&false) {
        unknown.clone_from(&hole);
    }
    let from = nearest(across, &unknown)?;
    let mut touched = Vec::new();
    let rows = regions.chunks_exact_mut(width).enumerate().take(y1).skip(y0).filter_map(|(y, row)| Some((y, row.get_mut(x0..x1)?)));
    let cells = rows.flat_map(|(y, row)| row.iter_mut().enumerate().map(move |(x, cell)| (y, x.saturating_add(x0), cell)));
    for (((y, x, cell), _), from) in cells.zip(&hole).zip(from).filter(|((_, hole), _)| **hole) {
        *cell = *view.get(from)?;
        for &(region, [cx, cy, r]) in discs {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            if dx * dx + dy * dy < r * r {
                *cell = region;
            }
        }
        touched.push(*cell);
    }
    touched.sort_unstable();
    touched.dedup();
    for region in touched {
        let [a, b, c, d] = reach.get_mut(region)?;
        (*a, *b, *c, *d) = (top.min(*a), bottom.max(*b), left.min(*c), right.max(*d));
    }
    Some(())
}

/// What nobody named, split by distance where the distances themselves leave a gap.
pub fn bands(sizes: &[f64], mine: &[usize], near: &[f32], regions: &[usize]) -> Option<Vec<Vec<usize>>> {
    let mut far = vec![0.0_f64; sizes.len()];
    for (&region, &near) in regions.iter().zip(near) {
        *far.get_mut(region)? += f64::from(near);
    }
    let mut order: Vec<(usize, f64, f64)> =
        mine.iter().map(|&k| Some((k, *far.get(k)? / sizes.get(k)?, *sizes.get(k)?))).collect::<Option<_>>()?;
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    let whole: f64 = order.iter().map(|(_, _, size)| size).sum();
    let mut cuts = vec![0, order.len()];
    for _ in 0..2 {
        // at most far, middle, near: the best cut in two of any band, while it is worth it
        let mut best = (0.0_f64, 0_usize);
        for &[lo, hi] in cuts.array_windows() {
            let band = order.get(lo..hi)?;
            if band.len() < 2 {
                continue;
            }
            let (mut all, mut weighted) = (0.0, 0.0);
            let sums: Vec<(f64, f64)> = band
                .iter()
                .map(|&(_, d, w)| {
                    all += w;
                    weighted += w * d;
                    (all, weighted)
                })
                .collect();
            let gains: Vec<f64> = sums
                .iter()
                .take(sums.len().saturating_sub(1))
                .map(|&(a, sum)| {
                    let b = all - a;
                    let apart = sum / a - (weighted - sum) / b;
                    a * b / all * (apart * apart) / whole
                })
                .collect();
            let k = series::argmax(&gains)?;
            let found = (*gains.get(k)?, lo.checked_add(k)?.checked_add(1)?);
            if found.0 > best.0 || (found.0 == best.0 && found.1 > best.1) {
                best = found;
            }
        }
        if best.0 < 0.006 {
            break;
        }
        cuts.push(best.1);
        cuts.sort_unstable();
    }
    cuts.array_windows().map(|&[lo, hi]| Some(order.get(lo..hi)?.iter().map(|(k, ..)| *k).collect())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_ids() {
        assert_eq!(["Old  Tree!", "--", "고양이 a", "ÀB"].map(slug), ["old-tree", "part", "a", "b"]);
    }

    #[test]
    fn a_thing_within_a_thing_is_its_child_and_a_second_word_is_a_second_name() {
        let square = |from: usize, to: usize| -> Vec<bool> {
            (0..30).flat_map(|y| (0..30).map(move |x| (from..to).contains(&x) && (from..to).contains(&y))).collect()
        };
        let (house, door) = (square(0, 30), square(10, 20));
        let parts = [Part { name: "door", mask: &door }, Part { name: "house", mask: &house }, Part { name: "gate", mask: &door }];
        let (layers, place) = arrange(30, 900, &parts).unwrap();
        assert_eq!(
            layers.iter().map(|l| (l.names.join(" "), l.parent)).collect::<Vec<_>>(),
            [(String::new(), None), ("house".to_owned(), None), ("door gate".to_owned(), Some(1)),]
        );
        assert_eq!((place[0], place[15 * 30 + 15]), (1, 2));
    }

    #[test]
    fn distances_with_two_gaps_make_three_bands() {
        let near = [0.1, 0.11, 0.5, 0.52, 0.9, 0.91_f32];
        assert_eq!(bands(&[1.0; 6], &[0, 1, 2, 3, 4, 5], &near, &[0, 1, 2, 3, 4, 5]), Some(vec![vec![0, 1], vec![2, 3], vec![4, 5]]));
        assert_eq!(bands(&[1.0; 2], &[1, 0], &[0.5, 0.5], &[0, 1]).map(|b| b.len()), Some(1));
    }
}
