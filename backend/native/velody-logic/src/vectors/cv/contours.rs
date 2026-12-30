//! `cv2.findContours` with `CHAIN_APPROX_NONE` (Suzuki's border following) and what is done with its contours.

pub type Point = [i32; 2];

pub struct Contour {
    pub points: Vec<Point>,
    /// The outline around a hole.
    pub parent: Option<usize>,
}

/// Right, then counterclockwise as seen on the screen.
const TURNS: [Point; 8] = [[1, 0], [1, -1], [0, -1], [-1, -1], [-1, 0], [-1, 1], [0, 1], [1, 1]];

/// The mask with an empty rim. 0 and 1 have not been visited; a border is its number, negative where nothing is to its right.
struct Field {
    across: i32,
    cells: Vec<i32>,
}

impl Field {
    fn new(width: usize, mask: &[u8]) -> Option<Self> {
        if mask.is_empty() || mask.len().checked_rem(width) != Some(0) {
            return None;
        }
        let across = width.checked_add(2)?;
        let mut cells = vec![0; across];
        for row in mask.chunks_exact(width) {
            cells.push(0);
            cells.extend(row.iter().map(|&on| i32::from(on != 0)));
            cells.push(0);
        }
        cells.extend(vec![0; across]);
        Some(Self { across: i32::try_from(across).ok()?, cells })
    }

    fn index(&self, [x, y]: Point) -> Option<usize> {
        usize::try_from(y.checked_mul(self.across)?.checked_add(x)?).ok()
    }

    fn get(&self, at: Point) -> i32 {
        self.index(at).and_then(|k| self.cells.get(k)).copied().unwrap_or(0)
    }

    /// Follows one border from its first pixel and marks it.
    fn follow(&mut self, start: Point, hole: bool, number: i32) -> Option<Vec<Point>> {
        let mut turn = if hole { 0 } else { 4 };
        let end = turn;
        let first = loop {
            turn = before(turn);
            let at = step(start, turn)?;
            if self.get(at) != 0 {
                break at;
            }
            if turn == end {
                let k = self.index(start)?;
                *self.cells.get_mut(k)? = number.checked_neg()?;
                return Some(vec![inner(start)?]);
            }
        };
        let mut points = Vec::new();
        let mut at = start;
        loop {
            let next = loop {
                turn = turn.checked_add(1)?;
                let next = step(at, turn)?;
                if self.get(next) != 0 {
                    break next;
                }
            };
            // past the pixel to the right, which is empty
            let open = turn > 8;
            turn &= 7;
            let k = self.index(at)?;
            let cell = self.cells.get_mut(k)?;
            if open {
                *cell = number.checked_neg()?;
            } else if *cell == 1 {
                *cell = number;
            }
            points.push(inner(at)?);
            if next == start && at == first {
                return Some(points);
            }
            at = next;
            turn = turn.checked_add(4)? & 7;
        }
    }
}

fn before(turn: usize) -> usize {
    turn.checked_sub(1).unwrap_or(7)
}

fn step([x, y]: Point, turn: usize) -> Option<Point> {
    let [dx, dy] = *TURNS.get(turn & 7)?;
    Some([x.checked_add(dx)?, y.checked_add(dy)?])
}

/// The place in the mask itself, without the rim.
fn inner([x, y]: Point) -> Option<Point> {
    Some([x.checked_sub(1)?, y.checked_sub(1)?])
}

/// Every border in the order of the rows: its points, whether it surrounds a hole and the outline it belongs to.
fn borders(width: usize, mask: &[u8], outermost: bool) -> Option<Vec<(Vec<Point>, Option<usize>)>> {
    let mut field = Field::new(width, mask)?;
    let rows = i32::try_from(field.cells.len()).ok()?.checked_div(field.across)?;
    let mut found: Vec<(Vec<Point>, Option<usize>)> = Vec::new();
    for y in 1..rows.checked_sub(1)? {
        let (mut previous, mut last) = (0, 0); // the last border seen in this row
        let row = field.index([1, y])?;
        for (x, k) in (1..field.across).zip(row..) {
            let mut here = *field.cells.get(k)?;
            if here == previous {
                continue;
            }
            let outline = previous == 0 && here == 1;
            let hole = here == 0 && previous >= 1;
            if outline || hole {
                if hole && previous > 1 {
                    last = previous;
                }
                if !(outermost && (hole || last > 0)) {
                    let number = i32::try_from(found.len()).ok()?.checked_add(2)?;
                    let start = [if hole { x.checked_sub(1)? } else { x }, y];
                    let owner = if hole {
                        // a hole beside a hole belongs to the same outline
                        let beside = usize::try_from(last.checked_abs()?.checked_sub(2)?).ok()?;
                        Some(found.get(beside)?.1.unwrap_or(beside))
                    } else {
                        None
                    };
                    found.push((field.follow(start, hole, number)?, owner));
                    here = field.get([x, y]);
                }
            }
            previous = here;
            if here != 0 && here != 1 {
                last = here;
            }
        }
    }
    Some(found)
}

/// `RETR_CCOMP`: the last outline first, each followed by its holes, the last one first.
pub fn components(width: usize, mask: &[u8]) -> Option<Vec<Contour>> {
    let found = borders(width, mask, false)?;
    let mut holes: Vec<Vec<Vec<Point>>> = Vec::new();
    holes.resize_with(found.len(), Vec::new);
    let mut outlines = Vec::new();
    for (k, (points, owner)) in found.into_iter().enumerate() {
        match owner {
            Some(owner) => holes.get_mut(owner)?.push(points),
            None => outlines.push((k, points)),
        }
    }
    let mut out = Vec::new();
    for (k, points) in outlines.into_iter().rev() {
        let parent = Some(out.len());
        out.push(Contour { points, parent: None });
        out.extend(std::mem::take(holes.get_mut(k)?).into_iter().rev().map(|points| Contour { points, parent }));
    }
    Some(out)
}

/// `RETR_EXTERNAL`: only what lies in nothing else, the last one first.
pub fn outer(width: usize, mask: &[u8]) -> Option<Vec<Vec<Point>>> {
    Some(borders(width, mask, true)?.into_iter().rev().map(|(points, _)| points).collect())
}

/// `cv2.contourArea`.
pub fn area(points: &[Point]) -> f64 {
    let next = points.iter().cycle().skip(1);
    let twice = points.iter().zip(next).fold(0.0, |sum, (a, b)| {
        let [[ax, ay], [bx, by]] = [a, b].map(|p| p.map(f64::from));
        sum + ax * by - ay * bx
    });
    (twice / 2.0).abs()
}

/// `cv2.boundingRect`: left, top, width and height.
pub fn bounds(points: &[Point]) -> Option<[i32; 4]> {
    let [mut left, mut top] = *points.first()?;
    let [mut right, mut bottom] = [left, top];
    for &[x, y] in points {
        (left, right) = (left.min(x), right.max(x));
        (top, bottom) = (top.min(y), bottom.max(y));
    }
    Some([left, top, right.checked_sub(left)?.checked_add(1)?, bottom.checked_sub(top)?.checked_add(1)?])
}

struct Sheet {
    width: usize,
    cells: Vec<u8>,
}

impl Sheet {
    fn new(width: usize, height: usize) -> Option<Self> {
        Some(Self { width, cells: vec![0; width.checked_mul(height)?] })
    }

    fn span(&mut self, y: i32, from: i32, to: i32) -> Option<()> {
        let row = usize::try_from(y).ok()?.checked_mul(self.width)?;
        let (from, to) = (usize::try_from(from).ok()?, usize::try_from(to).ok()?);
        self.cells.get_mut(row.checked_add(from)?..=row.checked_add(to)?)?.fill(1);
        Some(())
    }

    /// `LineIterator` with eight neighbours, from left to right.
    fn line(&mut self, a: Point, b: Point) -> Option<()> {
        let ([mut x, mut y], [ex, ey]) = if b[0] < a[0] { (b, a) } else { (a, b) };
        let (dx, dy) = (ex.checked_sub(x)?, ey.checked_sub(y)?);
        let (down, dy) = (dy.signum(), dy.checked_abs()?);
        let steep = dy > dx;
        let (long, short) = if steep { (dy, dx) } else { (dx, dy) };
        let mut error = long.checked_sub(short.checked_mul(2)?)?;
        for _ in 0..=long {
            self.span(y, x, x)?;
            let aside = error < 0;
            error = error.checked_sub(short.checked_mul(2)?)?;
            if aside {
                error = error.checked_add(long.checked_mul(2)?)?;
            }
            if steep || aside {
                y = y.checked_add(down)?;
            }
            if !steep || aside {
                x = x.checked_add(1)?;
            }
        }
        Some(())
    }
}

/// `cv2.drawContours` with thickness -1 on a sheet of the size of the contour: its width and the sheet.
pub fn filled(points: &[Point]) -> Option<(usize, Vec<u8>)> {
    let [left, top, width, height] = bounds(points)?;
    let mut sheet = Sheet::new(usize::try_from(width).ok()?, usize::try_from(height).ok()?)?;
    let mut crossings: Vec<Vec<i32>> = Vec::new();
    crossings.resize_with(usize::try_from(height).ok()?, Vec::new);
    for (&[ax, ay], &[bx, by]) in points.iter().zip(points.iter().cycle().skip(1)) {
        let (x, y) = (ax.checked_sub(left)?, ay.checked_sub(top)?);
        sheet.span(y, x, x)?;
        // Neighbours are one row apart at most, so that a crossing is a point.
        match by.cmp(&ay) {
            std::cmp::Ordering::Greater => crossings.get_mut(usize::try_from(y).ok()?)?.push(x),
            std::cmp::Ordering::Less => crossings.get_mut(usize::try_from(y.checked_sub(1)?).ok()?)?.push(bx.checked_sub(left)?),
            std::cmp::Ordering::Equal => {}
        }
    }
    for (y, row) in crossings.iter_mut().enumerate() {
        row.sort_unstable();
        for &[from, to] in row.as_chunks::<2>().0 {
            sheet.span(i32::try_from(y).ok()?, from, to)?;
        }
    }
    Some((sheet.width, sheet.cells))
}

/// The corners of the convex hull, from the leftmost on.
fn hull(width: usize, mask: &[u8]) -> Option<Vec<Point>> {
    let mut points: Vec<Point> = Vec::new();
    for (k, _) in mask.iter().enumerate().filter(|(_, on)| **on != 0) {
        points.push([i32::try_from(k.checked_rem(width)?).ok()?, i32::try_from(k.checked_div(width)?).ok()?]);
    }
    points.sort_unstable();
    if points.len() < 3 {
        return Some(points);
    }
    let left_turn = |[ax, ay]: Point, [bx, by]: Point, [cx, cy]: Point| {
        let (ux, uy, vx, vy) = (bx.checked_sub(ax)?, by.checked_sub(ay)?, cx.checked_sub(bx)?, cy.checked_sub(by)?);
        Some(i64::from(ux).checked_mul(i64::from(vy))? > i64::from(uy).checked_mul(i64::from(vx))?)
    };
    let half = |points: &mut dyn Iterator<Item = Point>| {
        let mut out: Vec<Point> = Vec::new();
        for p in points {
            while let [.., a, b] = *out.as_slice() {
                if left_turn(a, b, p)? {
                    break;
                }
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        Some(out)
    };
    let mut out = half(&mut points.iter().copied())?;
    out.extend(half(&mut points.iter().rev().copied())?);
    Some(out)
}

/// `cv2.fillConvexPoly` of the `cv2.convexHull` of everything in the mask.
pub fn hull_mask(width: usize, height: usize, mask: &[u8]) -> Option<Vec<u8>> {
    const ONE: i64 = 1 << 16;
    let points = hull(width, mask)?;
    let mut sheet = Sheet::new(width, height)?;
    let count = points.len();
    for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
        sheet.line(a, b)?;
    }
    let (Some(top), Some(bottom)) = (points.iter().map(|p| p[1]).min(), points.iter().map(|p| p[1]).max()) else {
        return Some(sheet.cells);
    };
    if count < 3 {
        return Some(sheet.cells);
    }
    let start = points.iter().position(|p| p[1] == top)?;
    // Two sides walk down from the top, one forwards and one backwards: corner, step, x, change of x and last row.
    let mut sides = [(start, 1, -ONE, 0, top), (start, count.checked_sub(1)?, -ONE, 0, top)];
    let mut edges = count;
    for y in top..=bottom {
        for (corner, by, x, change, last) in &mut sides {
            if y < *last {
                continue;
            }
            let mut from = *corner;
            while let Some(left) = edges.checked_sub(1) {
                edges = left;
                let to = from.checked_add(*by)?.checked_rem(count)?;
                let ([x0, _], [x1, y1]) = (*points.get(from)?, *points.get(to)?);
                if y1 > y {
                    let rows = i64::from(y1.checked_sub(y)?);
                    let (x0, x1) = (i64::from(x0).checked_mul(ONE)?, i64::from(x1).checked_mul(ONE)?);
                    *change = x1.checked_sub(x0)?.checked_mul(2)?.checked_add(rows)?.checked_div(rows.checked_mul(2)?)?;
                    (*corner, *x, *last) = (to, x0, y1);
                    break;
                }
                from = to;
            }
        }
        let [a, b] = [sides[0].2, sides[1].2].map(|x| x.saturating_add(ONE >> 1) >> 16);
        let edge = i64::try_from(width).ok()?.checked_sub(1)?;
        let (from, to) = (a.min(b).max(0), a.max(b).min(edge));
        if from <= to {
            sheet.span(y, i32::try_from(from).ok()?, i32::try_from(to).ok()?)?;
        }
        for (_, _, x, change, _) in &mut sides {
            *x = x.checked_add(*change)?;
        }
    }
    Some(sheet.cells)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_is_an_outline_and_its_hole() {
        let ring = [1, 1, 1, 1, 0, 1, 1, 1, 1];
        let found = components(3, &ring).unwrap();
        assert_eq!(found.iter().map(|c| c.parent).collect::<Vec<_>>(), [None, Some(0)]);
        assert_eq!(found[0].points, [[0, 0], [0, 1], [0, 2], [1, 2], [2, 2], [2, 1], [2, 0], [1, 0]]);
        assert_eq!(found[1].points, [[0, 1], [1, 0], [2, 1], [1, 2]]);
        assert_eq!((area(&found[0].points), bounds(&found[1].points)), (4.0, Some([0, 0, 3, 3])));
        assert_eq!(filled(&found[1].points), Some((3, vec![0, 1, 0, 1, 1, 1, 0, 1, 0])));
    }

    #[test]
    fn what_lies_in_a_hole_is_not_outermost() {
        let mut mask = [1_u8; 25];
        for k in [6, 7, 8, 11, 13, 16, 17, 18] {
            mask[k] = 0;
        }
        assert_eq!((components(5, &mask).unwrap().len(), outer(5, &mask).unwrap().len()), (3, 1));
        assert_eq!(hull_mask(2, 2, &[1, 0, 0, 1]), Some(vec![1, 0, 0, 1]));
    }
}
