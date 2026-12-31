//! A picture becomes a drawing (`tools/stage/vectors/tracer.py`): few smooth shapes, sorted into the things they belong to.

use super::axis::axis;
use super::curves::outline;
use super::cv::colour::{blur, lab, median, shade, slopes};
use super::cv::contours::outer;
use super::cv::morph::dilate;
use super::disc::{Disc, disc};
use super::hands;
use super::layers::{Layer, Part, absorb, arrange, bands, fill, reclaim, settle, stack, uncover};
use super::moments::{model, moments};
use super::path::path;
use super::quantize::{flood, purify};
use super::regions::{Border, borders, boxes, compact, merge, tidy};
use crate::py::num;
use crate::series;
use std::fmt::Write;
use std::hint::black_box;

type Sums = [f64; 16];

/// Lab units: a colour change that the eye would miss is drawn flat.
const STEP: f64 = 4.5;
/// Lab units per pixel: from here on an edge is followed exactly; fainter and hidden ones ever more loosely.
const CLEAR: f32 = 9.0;
/// Pixels the drawing reaches beyond the frame, so that the frame itself is never an outline.
const EDGE: usize = 8;
/// First regions at most: more would only cost time.
const GRAIN: usize = 25_000;

/// The picture to trace. `near` is 0 far and 1 near; `alpha` is there for a cut-out.
pub struct Picture<'a> {
    pub width: usize,
    pub rgb: &'a [[u8; 3]],
    pub alpha: Option<&'a [u8]>,
    pub near: &'a [f32],
}

struct Split {
    first: Vec<usize>,
    n: usize,
    /// The colours without mixed edge pixels.
    pure: Vec<[f32; 3]>,
    lab: Vec<[f32; 3]>,
    /// How strong an edge every pixel sees.
    edge: Vec<f32>,
}

fn split(width: usize, rgb: &[[u8; 3]]) -> Option<Split> {
    let lab = lab(rgb);
    let [dx, dy] = slopes(width, &blur(width, &lab)?)?;
    let steep = |[x0, x1, x2]: [f32; 3], [y0, y1, y2]: [f32; 3]| (x0 * x0 + y0 * y0) + (x1 * x1 + y1 * y1) + (x2 * x2 + y2 * y2);
    let change: Vec<f32> = dx.as_chunks().0.iter().zip(dy.as_chunks().0).map(|(x, y)| steep(*x, *y).sqrt()).collect();
    let edge = dilate(width, &change, 3)?;
    let (mut pure, mut calm) = (median(width, &lab)?, change);
    purify(width, &mut pure, &mut calm, 2)?;
    let mut alike = 1.5;
    let (mut first, mut n) = flood(width, &pure, alike)?;
    while n > GRAIN {
        // brush strokes and film grain: nothing that will be drawn
        alike *= 2.0;
        (first, n) = flood(width, &pure, alike)?;
    }
    Some(Split { first, n, pure, lab, edge })
}

/// One colour, or a straight gradient when the region changes visibly from one end to the other.
fn paint(sums: &Sums, tag: &str, defs: &mut Vec<String>) -> Option<String> {
    let [x, y, l, a, b, xl, xa, xb, yl, ya, yb, _] = model(sums)?;
    let slope = [[xl, xa, xb], [yl, ya, yb]];
    let ([u, v], strength) = axis(slope);
    let [n, _, _, xx, xy, yy, ..] = *sums;
    let (xx, xy, yy) = (xx / n - x * x, xy / n - x * y, yy / n - y * y);
    let long = series::py_max((u * xx + v * xy) * u + (u * xy + v * yy) * v, 0.0);
    let half = 1.7 * long.powf(black_box(0.5));
    let mean = [l, a, b];
    if strength * half * 2.0 < STEP {
        return Some(shade(mean));
    }
    let along = |c: usize| Some(u * slope.first()?.get(c)? + v * slope.last()?.get(c)?);
    let change = [along(0)?, along(1)?, along(2)?];
    let [from, to] = [-half, half].map(|k| shade(series::add(mean, series::scale(change, k))));
    let name = format!("{tag}{}", defs.len());
    let [x1, y1, x2, y2] = [x - u * half, y - v * half, x + u * half, y + v * half].map(|p| num::fixed(p, 0));
    defs.push(format!(
        "<linearGradient id=\"{name}\" gradientUnits=\"userSpaceOnUse\" x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\">\
         <stop stop-color=\"{from}\"/><stop offset=\"1\" stop-color=\"{to}\"/></linearGradient>"
    ));
    Some(format!("url(#{name})"))
}

/// The first and last row and the first and last column that a group of regions reaches.
fn hull(reach: &[[usize; 4]], mine: &[usize]) -> Option<[usize; 4]> {
    let mut all: Option<[usize; 4]> = None;
    for &region in mine {
        let [a, b, c, d] = *reach.get(region)?;
        all = Some(all.map_or([a, b, c, d], |[top, bottom, left, right]| [top.min(a), bottom.max(b), left.min(c), right.max(d)]));
    }
    all
}

/// The picture of regions while it is drawn from the front to the back.
struct Canvas {
    width: usize,
    regions: Vec<usize>,
    loose: Vec<f32>,
    reach: Vec<[usize; 4]>,
}

impl Canvas {
    /// The shapes of one layer, large ones first; each reaches a little under the next, so no seam ever shows.
    fn draw(&self, mine: &[usize], fills: &[String], tolerance: f64, disc: Option<&(usize, Disc)>, out: &mut String) -> Option<()> {
        let [top, bottom, left, right] = hull(&self.reach, mine)?;
        let mut size = vec![0_usize; self.reach.len()];
        let rows = || self.regions.chunks_exact(self.width).zip(self.loose.chunks_exact(self.width)).take(bottom).skip(top);
        for (row, _) in rows() {
            for &region in row.get(left..right)? {
                let n = size.get_mut(region)?;
                *n = n.checked_add(1)?;
            }
        }
        let size = |region: usize| size.get(region).copied().unwrap_or(0);
        let mut order: Vec<usize> = mine.iter().copied().filter(|&region| size(region) > 0).collect();
        order.sort_by_key(|&region| std::cmp::Reverse(size(region)));
        // 0 is what does not belong to this layer.
        let mut rank = vec![0_usize; self.reach.len()];
        for (k, &region) in order.iter().enumerate() {
            *rank.get_mut(region)? = k.checked_add(1)?;
        }
        let across = right.checked_sub(left)?.checked_add(6)?;
        let (mut level, mut slack) = (vec![0_usize; across.checked_mul(3)?], Vec::new());
        for (row, loose) in rows() {
            level.extend([0; 3]);
            for &region in row.get(left..right)? {
                level.push(*rank.get(region)?);
            }
            level.extend([0; 3]);
            let loose = loose.get(left..right)?;
            slack.extend([*loose.first()?; 3]);
            slack.extend_from_slice(loose);
            slack.extend([*loose.last()?; 3]);
        }
        level.extend(vec![0; across.checked_mul(3)?]);
        let (first, last) = (slack.get(..across)?.to_vec(), slack.get(slack.len().checked_sub(across)?..)?.to_vec());
        let slack = [first.repeat(3), slack, last.repeat(3)].concat();

        let shape = |k: usize, &region: &usize| {
            let mut out = String::new();
            let fill = fills.get(region)?;
            if let Some((_, [x, y, r])) = disc.filter(|(whole, _)| *whole == region) {
                // a sun or a moon is a true circle
                let [x, y] = [x, y].map(|p| num::fixed(p - 8.0, 1));
                write!(out, "<circle fill=\"{fill}\" cx=\"{x}\" cy=\"{y}\" r=\"{}\"/>", num::fixed(*r, 1)).ok()?;
                return Some(out);
            }
            let [a, b, c, d] = *self.reach.get(region)?;
            let (a, b) = (a.checked_sub(top)?, b.checked_sub(top)?.checked_add(6)?);
            let (c, d) = (c.checked_sub(left)?, d.checked_sub(left)?.checked_add(6)?);
            let (mut own, mut later, mut view) = (Vec::new(), Vec::new(), Vec::new());
            let own_rank = k.checked_add(1)?;
            for (level, slack) in level.chunks_exact(across).zip(slack.chunks_exact(across)).take(b).skip(a) {
                own.extend(level.get(c..d)?.iter().map(|&rank| u8::from(rank == own_rank)));
                later.extend(level.get(c..d)?.iter().map(|&rank| rank > own_rank));
                view.extend_from_slice(slack.get(c..d)?);
            }
            let wide = d.checked_sub(c)?;
            let mut shape = dilate(wide, &own, 5)?;
            for ((shape, own), later) in shape.iter_mut().zip(&own).zip(&later) {
                *shape = *own | (*shape & u8::from(*later));
            }
            let mut curves = outline(wide, &shape, &later, &view, tolerance)?;
            if curves.is_empty() {
                return Some(out);
            }
            // three pixels of padding here and `EDGE` around the picture
            let shift = |from: usize, at: usize| from.checked_add(at).map(|p| p as f64 - 11.0);
            let (dx, dy) = (shift(left, c)?, shift(top, a)?);
            for [x0, y0, x1, y1, x2, y2, x3, y3] in curves.iter_mut().flatten() {
                for x in [x0, x1, x2, x3] {
                    *x += dx;
                }
                for y in [y0, y1, y2, y3] {
                    *y += dy;
                }
            }
            write!(out, "<path fill=\"{fill}\" d=\"{}\"/>", path(&curves)?).ok()?;
            Some(out)
        };
        out.extend(hands::each(&order, shape)?);
        Some(())
    }
}

/// `np.pad(cells, EDGE, mode="edge")`.
fn padded<T: Copy>(width: usize, cells: &[T]) -> Option<Vec<T>> {
    let mut out = Vec::new();
    for row in cells.chunks_exact(width) {
        out.extend([*row.first()?; EDGE]);
        out.extend_from_slice(row);
        out.extend([*row.last()?; EDGE]);
    }
    let wide = width.checked_add(EDGE.checked_mul(2)?)?;
    let (first, last) = (out.get(..wide)?.to_vec(), out.get(out.len().checked_sub(wide)?..)?.to_vec());
    Some([first.repeat(EDGE), out, last.repeat(EDGE)].concat())
}

/// `np.median` of `float32`.
fn middle(mut v: Vec<f32>) -> Option<f64> {
    let half = v.len() >> 1;
    let even = v.len().is_multiple_of(2);
    if v.is_empty() {
        return None;
    }
    let (below, &mut high, _) = v.select_nth_unstable_by(half, f32::total_cmp);
    let value = if even { (below.iter().copied().max_by(f32::total_cmp)? + high) / 2.0 } else { high };
    Some(f64::from(value))
}

/// The regions of a picture, whose they are, and what is known about their colours.
struct Plan<'a> {
    regions: &'a [usize],
    owners: &'a [i32],
    sums: &'a [Sums],
    edge: &'a [f32],
}

fn compose(picture: &Picture, plan: &Plan, named: &[Layer], tag: &str, tolerance: f64) -> Option<String> {
    let (width, regions, sums) = (picture.width, plan.regions, plan.sums);
    let height = regions.len().checked_div(width)?;
    let id = |layer: usize| i32::try_from(layer).ok();
    let mut layers = named.to_vec();
    let mut owners = plan.owners.to_vec();
    let sizes: Vec<f64> = sums.iter().map(|&[n, ..]| n).collect();
    let rest: Vec<usize> = owners.iter().enumerate().filter(|(_, owner)| **owner == 0).map(|(k, _)| k).collect();
    if !rest.is_empty() {
        let groups = bands(&sizes, &rest, picture.near, regions)?;
        let words: &[&str] = match groups.len() {
            1 => &["back"],
            2 => &["far", "near"],
            _ => &["far", "middle", "near"],
        };
        for (k, (word, group)) in words.iter().zip(groups).enumerate() {
            let word = (*word).to_owned();
            if k == 0 {
                layers.first_mut()?.names = vec![word];
                continue;
            }
            for region in group {
                *owners.get_mut(region)? = id(layers.len())?;
            }
            layers.push(Layer::new(vec![word.clone()], word, None));
        }
    }
    let place: Vec<i32> = regions.iter().map(|&region| owners.get(region).copied()).collect::<Option<_>>()?;
    let large = 0.002 * height as f64 * width as f64;
    let mut discs: Vec<(usize, Disc)> = Vec::new();
    for layer in 1..named.len() {
        let own = id(layer)?;
        let size: f64 = owners.iter().zip(&sizes).filter(|(owner, _)| **owner == own).map(|(_, n)| n).sum();
        if size <= large {
            continue;
        }
        let mask: Vec<u8> = place.iter().map(|&at| u8::from(at == own)).collect();
        let mut longest: Vec<[i32; 2]> = Vec::new();
        for contour in outer(width, &mask)? {
            if contour.len() > longest.len() {
                longest = contour;
            }
        }
        let inside = mask.iter().enumerate().filter(|(_, on)| **on != 0);
        let inside = inside.filter_map(|(k, _)| Some([k.checked_rem(width)?, k.checked_div(width)?]));
        if let Some(found) = disc(&longest, inside) {
            discs.push((layer, found));
        }
    }
    let mut order = stack(width, &layers, &place, picture.near, &discs)?;
    order.retain(|&layer| id(layer).is_some_and(|layer| owners.contains(&layer)));
    let first_name = |layers: &[Layer], layer: usize| layers.get(layer)?.names.first().cloned();
    let names: Vec<String> = order.iter().map(|&layer| first_name(&layers, layer)).collect::<Option<_>>()?;
    for (at, (&layer, name)) in order.iter().zip(&names).enumerate() {
        let count = names.iter().filter(|other| *other == name).count();
        let index = names.iter().take(at).filter(|other| *other == name).count();
        let layer = layers.get_mut(layer)?;
        (layer.index, layer.count) = (index, count);
        layer.label = if count == 1 { name.clone() } else { format!("{name}-{}", index.checked_add(1)?) };
    }

    let mut defs = Vec::new();
    let fills: Vec<String> = sums.iter().map(|sums| paint(sums, tag, &mut defs)).collect::<Option<_>>()?;
    let wide = width.checked_add(EDGE.checked_mul(2)?)?;
    let loose: Vec<f32> = plan.edge.iter().map(|edge| (CLEAR / (edge + 0.1)).clamp(1.0, 2.5)).collect();
    let seen = padded(width, regions)?;
    let mut canvas = Canvas { width: wide, reach: boxes(wide, &seen, owners.len())?, regions: seen, loose: padded(width, &loose)? };
    let mut spans: Vec<Vec<usize>> = vec![Vec::new(); layers.len()];
    for (region, &owner) in owners.iter().enumerate() {
        if let Ok(owner) = usize::try_from(owner) {
            spans.get_mut(owner)?.push(region);
        }
    }
    for &k in &order {
        let [a, b, c, d] = hull(&canvas.reach, spans.get(k)?)?;
        let own = id(k)?;
        let near = place.iter().zip(picture.near).filter(|(at, _)| **at == own).map(|(_, near)| *near).collect();
        let layer = layers.get_mut(k)?;
        layer.depth = middle(near)?;
        let [a, b, c, d] = [a, b, c, d].map(|p| p.saturating_sub(EDGE));
        layer.frame = [c, a, d.min(width), b.min(height)];
    }
    let mut whole: Vec<(usize, (usize, Disc))> = Vec::new();
    for &(layer, [x, y, r]) in discs.iter().filter(|(layer, _)| order.contains(layer)) {
        let mine = spans.get(layer)?;
        let parts: Vec<f64> = mine.iter().map(|&region| sizes.get(region).copied()).collect::<Option<_>>()?;
        whole.push((layer, (*mine.get(series::argmax(&parts)?)?, [x + 8.0, y + 8.0, r])));
    }
    // What may continue behind a part; a disc only fills its own circle.
    let round = |owner: i32| whole.iter().any(|(layer, _)| id(*layer) == Some(owner));
    let broad: Vec<bool> = sizes.iter().zip(&owners).map(|(&n, &owner)| n > large && !round(owner)).collect();
    let disc_of = |layer: usize| whole.iter().find(|(k, _)| *k == layer).map(|(_, disc)| disc);
    let mut drawn = vec![String::new(); layers.len()];
    // From the front: draw a layer, then uncover what it hid.
    for (at, &layer) in order.iter().enumerate().rev() {
        let mine = spans.get(layer)?;
        canvas.draw(mine, &fills, tolerance, disc_of(layer), drawn.get_mut(layer)?)?;
        let frame = hull(&canvas.reach, mine)?;
        let mut gone = vec![false; owners.len()];
        for &region in mine {
            *gone.get_mut(region)? = true;
        }
        let [top, bottom, left, right] = frame;
        let rows = canvas.regions.chunks_exact(wide).zip(canvas.loose.chunks_exact_mut(wide)).take(bottom).skip(top);
        for (row, loose) in rows {
            for (region, loose) in row.get(left..right)?.iter().zip(loose.get_mut(left..right)?) {
                if *gone.get(*region)? {
                    *loose = 4.0;
                }
            }
        }
        let behind: Vec<(usize, Disc)> = order.iter().take(at).filter_map(|&layer| disc_of(layer).copied()).collect();
        uncover(wide, &mut canvas.regions, &gone, frame, &behind, &mut canvas.reach, &broad)?;
    }

    let mut body = String::new();
    for &layer in &order {
        if layers.get(layer)?.parent.is_none() {
            group(layer, &order, &layers, &drawn, &mut body)?;
        }
    }
    let defs = defs.concat();
    Some(format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\"><defs>{defs}</defs>{body}</svg>"))
}

fn group(at: usize, order: &[usize], layers: &[Layer], drawn: &[String], out: &mut String) -> Option<()> {
    let layer = layers.get(at)?;
    let [x1, y1, x2, y2] = layer.frame;
    write!(
        out,
        "<g id=\"{}\" class=\"{}\" transform-origin=\"{} {}\" style=\"--i:{};--n:{};--near:{}\">{}",
        layer.label,
        layer.names.join(" "),
        x1.checked_add(x2)? >> 1,
        y1.checked_add(y2)? >> 1,
        layer.index,
        layer.count,
        num::fixed(layer.depth, 2),
        drawn.get(at)?,
    )
    .ok()?;
    for &child in order {
        if layers.get(child)?.parent == Some(at) {
            group(child, order, layers, drawn, out)?;
        }
    }
    out.push_str("</g>");
    Some(())
}

/// The SVG of a picture. `tag` is a short prefix that keeps gradient names apart on a page; at most `shapes` regions and, if
/// that can be had, `limit` characters.
pub fn trace(picture: &Picture, parts: &[Part], tag: &str, mut shapes: usize, limit: usize) -> Option<String> {
    let &Picture { width, rgb, alpha, near } = picture;
    let pixels = rgb.len();
    if near.len() != pixels || alpha.is_some_and(|alpha| alpha.len() != pixels) {
        return None;
    }
    let (layers, mut place) = arrange(width, pixels, parts)?;
    let empty = layers.len();
    for (at, _) in place.iter_mut().zip(alpha.into_iter().flatten()).filter(|(_, alpha)| **alpha <= 127) {
        *at = empty;
    }
    let Split { first, n, pure, lab, edge } = split(width, rgb)?;
    let slots = empty.checked_add(1)?;
    let (mut regions, owners) = settle(width, &first, n, &place, slots, alpha.is_some())?;
    absorb(width, &mut regions, &owners, pixels.checked_div(4000)?)?;
    let kept = |owners: &[i32], kept: &[usize]| kept.iter().map(|&k| owners.get(k).copied()).collect::<Option<Vec<i32>>>();
    let names = compact(&mut regions, owners.len())?;
    let mut owners = kept(&owners, &names)?;
    let mut sums = moments(width, &regions, owners.len(), &pure)?;
    // What somebody named and what is small (an eye, a lantern) keeps detail that a large plain does without.
    let mut area = vec![0_usize; slots];
    for &at in &place {
        let n = area.get_mut(at)?;
        *n = n.checked_add(1)?;
    }
    let mut care: Vec<f64> = area.iter().map(|&n| (0.03 / (n as f64 / pixels as f64).max(1e-6)).sqrt().clamp(1.0, 4.0)).collect();
    *care.first_mut()? = 1.0;
    let nothing = i32::try_from(empty).ok()?;
    // dense: bytes that a pixel of border takes at least
    let (mut worth, mut tolerance, mut dense) = (45.0_f64, 0.6_f64, 1.4_f64);
    loop {
        let mut edges = borders(width, &regions, &owners)?;
        for Border(a, _, length) in &mut edges {
            // the empty place is -1 after the first round
            let owner = usize::try_from(*owners.get(*a)?).unwrap_or(empty);
            *length /= care.get(owner)?;
        }
        let last = edges.is_empty(); // every part is one shape already
        let joined = merge(&mut sums, edges, worth, shapes)?;
        for region in &mut regions {
            *region = *joined.get(*region)?;
        }
        let names = compact(&mut regions, owners.len())?;
        owners = kept(&owners, &names)?;
        for owner in owners.iter_mut().filter(|owner| **owner == nothing) {
            *owner = -1;
        }
        let sums_kept: Vec<Sums> = names.iter().map(|&k| sums.get(k).copied()).collect::<Option<_>>()?;
        owners = reclaim(width, &regions, &owners, &sums_kept, pixels.checked_div(700)?)?;
        if owners.contains(&-2) {
            let crumbs: Vec<bool> = regions.iter().map(|&k| owners.get(k).map(|&owner| owner == -2)).collect::<Option<_>>()?;
            fill(width, &mut regions, &crumbs)?;
        }
        tidy(width, &mut regions, &owners, &sums_kept, &lab, worth, 6)?;
        let names = compact(&mut regions, owners.len())?;
        owners = kept(&owners, &names)?;
        sums = moments(width, &regions, owners.len(), &pure)?;
        let beside = regions.chunks_exact(width).flat_map(|row| row.array_windows()).filter(|[a, b]| a != b).count();
        let below = regions.iter().zip(regions.iter().skip(width)).filter(|(a, b)| a != b).count();
        let border = beside.checked_add(below)? as f64;
        let mut size = border * dense;
        if size <= limit as f64 || last {
            let plan = Plan { regions: &regions, owners: &owners, sums: &sums, edge: &edge };
            let svg = compose(picture, &plan, &layers, tag, tolerance)?;
            let long = svg.chars().count();
            if long <= limit || last {
                return Some(svg);
            }
            size = long as f64;
            dense = size / border * 0.85;
        }
        let over = size / limit as f64 * 1.05;
        worth *= over.powf(black_box(2.0));
        tolerance = series::py_min(tolerance * over.powf(black_box(0.5)), 1.2);
        let fewer = num::trunc(shapes.min(owners.len()) as f64 / over.powf(black_box(0.6))).ok()?;
        shapes = usize::try_from(fewer).ok()?;
    }
}
