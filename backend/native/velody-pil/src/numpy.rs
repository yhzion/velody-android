//! What numpy reckons on a picture (`painter.lift`, `surfaces.seamless`, `postcard.mat`), in `f32` and in numpy's order,
//! so that every rounding falls the same way.

use crate::{Mode, Picture, PilError, Result, convert, geometry, resize};

/// The side of a finished tile.
const SIDE: u32 = 768;

/// numpy's sum of floats: pairs of halves down to 128, eight running sums below that.
fn pairwise(length: usize, value: &impl Fn(usize) -> f32) -> f32 {
    fn part(start: usize, length: usize, value: &impl Fn(usize) -> f32) -> f32 {
        if length < 8 {
            (start..start + length).map(value).fold(0.0, |sum, v| sum + v)
        } else if length <= 128 {
            let mut sums: [f32; 8] = std::array::from_fn(|lane| value(start + lane));
            let whole = length - length % 8;
            for at in (8..whole).step_by(8) {
                for (lane, sum) in sums.iter_mut().enumerate() {
                    *sum += value(start + at + lane);
                }
            }
            let [a, b, c, d, e, f, g, h] = sums;
            (start + whole..start + length).map(value).fold(((a + b) + (c + d)) + ((e + f) + (g + h)), |sum, v| sum + v)
        } else {
            let half = length / 2 - length / 2 % 8;
            part(start, half, value) + part(start + half, length - half, value)
        }
    }
    part(0, length, value)
}

fn mean(length: usize, value: &impl Fn(usize) -> f32) -> f32 {
    pairwise(length, value) / length as f32
}

/// `np.median` of bytes counted by value: the mean of the two middle ones.
fn median(counts: &[u64; 256]) -> f32 {
    let total: u64 = counts.iter().sum();
    let nth = |place: u64| {
        let mut before = 0;
        counts.iter().position(|count| {
            before += count;
            before > place
        })
    };
    let low = nth(total.saturating_sub(1) / 2).unwrap_or(0);
    let high = nth(total / 2).unwrap_or(0);
    (low as f32 + high as f32) / 2.0
}

/// `getbbox` of the pixels of an `RGBA` picture whose alpha is above 12, and that part of the picture; all of it when
/// there is none, as `crop(None)` gives it.
pub(crate) fn trimmed(pic: Picture) -> Result<Picture> {
    match solid_box(&pic, 12) {
        Some(found) if found != (0, 0, pic.width as i32, pic.height as i32) => geometry::crop(&pic, found),
        _ => Ok(pic),
    }
}

/// The smallest box around the pixels of an `RGBA` picture whose alpha is above `floor`.
pub(crate) fn solid_box(pic: &Picture, floor: u8) -> Option<(i32, i32, i32, i32)> {
    let mut found: Option<(usize, usize, usize, usize)> = None;
    for (y, row) in pic.data.chunks_exact(pic.stride().max(1)).enumerate() {
        let pixels = row.as_chunks::<4>().0;
        let Some(left) = pixels.iter().position(|pixel| pixel[3] > floor) else { continue };
        let right = pixels.iter().rposition(|pixel| pixel[3] > floor).unwrap_or(left) + 1;
        found = Some(match found {
            None => (left, y, right, y + 1),
            Some((a, b, c, _)) => (a.min(left), b, c.max(right), y + 1),
        });
    }
    found.map(|(left, top, right, bottom)| (left as i32, top as i32, right as i32, bottom as i32))
}

/// `painter.lift`: the cut-out thing without the grey that its soft edges took from the background, trimmed to its own
/// size. `pic` holds four bands a pixel, the fourth taken as alpha, and is changed where it lies.
pub(crate) fn lift(mut pic: Picture) -> Result<Picture> {
    if pic.mode != Mode::RGBA {
        return Err(PilError::BadMode);
    }
    // The ground is the middle colour of what is clearly see-through: alpha / 255 < 0.01.
    let mut counts = [[0_u64; 256]; 3];
    let mut any = false;
    for &[r, g, b, a] in pic.data.as_chunks::<4>().0 {
        if f32::from(a) / 255.0 < 0.01 {
            any = true;
            for (count, value) in counts.iter_mut().zip([r, g, b]) {
                count[usize::from(value)] += 1;
            }
        }
    }
    let ground = if any { counts.map(|count| median(&count)) } else { [0.0; 3] };
    for pixel in pic.data.as_chunks_mut::<4>().0 {
        let alpha = f32::from(pixel[3]) / 255.0;
        if alpha > 0.05 {
            for (value, ground) in pixel[..3].iter_mut().zip(ground) {
                *value = ((f32::from(*value) - (1.0 - alpha) * ground) / alpha.max(0.05)).clamp(0.0, 255.0) as u8;
            }
        }
        pixel[3] = (alpha * 255.0) as u8;
    }
    trimmed(pic)
}

/// Rows of pixels of three floats.
struct Field {
    rows: usize,
    columns: usize,
    data: Vec<f32>,
}

impl Field {
    fn at(&self, row: usize, column: usize, band: usize) -> f32 {
        self.data[(row * self.columns + column) * 3 + band]
    }

    /// The first `columns` of every row, rows and columns swapped.
    fn turned(&self, columns: usize) -> Self {
        let mut data = vec![0.0; columns * self.rows * 3];
        for (column, out) in data.chunks_exact_mut((self.rows * 3).max(1)).enumerate() {
            for (row, pixel) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let from = (row * self.columns + column) * 3;
                pixel.copy_from_slice(&self.data[from..from + 3]);
            }
        }
        Self { rows: columns, columns: self.rows, data }
    }

    /// `surfaces._join`: joins the right end to the left along a low-cost path through their overlap, and returns how
    /// wide the joined picture is. `turned`: the field stands for a transposed view, whose means numpy takes column by
    /// column.
    fn join(&mut self, turned: bool) -> usize {
        let (rows, columns) = (self.rows, self.columns);
        // The repeat distance first, so that brick courses and other regular patterns meet in phase.
        let band = SIDE as usize / 8;
        let scanned = rows.div_ceil(4);
        let cost_of = |period: usize| {
            let square = |row: usize, column: usize| {
                let difference = self.at(row * 4, column, 1) - self.at(row * 4, column + period, 1);
                difference * difference
            };
            if turned {
                mean(scanned * band, &|at| square(at % scanned, at / scanned))
            } else {
                mean(scanned * band, &|at| square(at / band, at % band))
            }
        };
        let mut period = SIDE as usize - band;
        let mut least = cost_of(period);
        for candidate in period + 1..=SIDE as usize + band {
            let cost = cost_of(candidate);
            if cost < least {
                (period, least) = (candidate, cost);
            }
        }
        let overlap = columns - period;
        let width = overlap - 12;
        let distance = |row: usize, column: usize| {
            let squares = std::array::from_fn::<f32, 3, _>(|band| {
                let difference = self.at(row, column + 6, band) - self.at(row, period + column + 6, band);
                difference * difference
            });
            pairwise(3, &|at| squares[at]) / 3.0
        };
        let mut trace = vec![0_i8; rows * width];
        let mut cost: Vec<f32> = (0..width).map(|column| distance(0, column)).collect();
        let mut next = vec![0.0; width];
        for row in 1..rows {
            for (column, out) in next.iter_mut().enumerate() {
                let left = if column == 0 { f32::INFINITY } else { cost[column - 1] };
                let right = cost.get(column + 1).copied().unwrap_or(f32::INFINITY);
                let (mut step, mut best) = (-1, left);
                if cost[column] < best {
                    (step, best) = (0, cost[column]);
                }
                if right < best {
                    (step, best) = (1, right);
                }
                trace[row * width + column] = step;
                *out = distance(row, column) + best;
            }
            std::mem::swap(&mut cost, &mut next);
        }
        let mut path = vec![0_usize; rows];
        let mut at = 0;
        for column in 1..width {
            if cost[column] < cost[at] {
                at = column;
            }
        }
        for row in (0..rows).rev() {
            path[row] = at;
            at = at.saturating_add_signed(isize::from(trace[row * width + at]));
        }
        for (row, line) in self.data.chunks_exact_mut(columns * 3).enumerate() {
            let (left, right) = line.split_at_mut(period * 3);
            for (column, (left, right)) in left.as_chunks_mut::<3>().0.iter_mut().zip(right.as_chunks::<3>().0).enumerate() {
                let t = ((column as i64 - path[row] as i64) as f64 / 12.0).clamp(0.0, 1.0);
                let share = t * t * (3.0 - 2.0 * t);
                for (left, right) in left.iter_mut().zip(right) {
                    *left = (f64::from(*right) + f64::from(*left - *right) * share) as f32;
                }
            }
        }
        period
    }

    /// Brings the first and last rows together, or with `across` the first and last columns, fading over eight.
    fn close(&mut self, across: bool) {
        let (lines, length) = if across { (self.columns, self.rows) } else { (self.rows, self.columns) };
        let place = |line: usize, at: usize, columns: usize| if across { (at * columns + line) * 3 } else { (line * columns + at) * 3 };
        for at in 0..length {
            for band in 0..3 {
                let delta = (self.data[place(lines - 1, at, self.columns) + band] - self.data[place(0, at, self.columns) + band]) * 0.5;
                for j in 0..8_u8 {
                    let fade = 1.0 - f64::from(j) / 8.0;
                    let fix = delta * (fade * fade) as f32;
                    self.data[place(usize::from(j), at, self.columns) + band] += fix;
                    self.data[place(lines - 1 - usize::from(j), at, self.columns) + band] -= fix;
                }
            }
        }
    }
}

/// `surfaces.seamless`: a surface of 768 pixels a side that repeats without a seam, of an `RGB` painting. With
/// `brushed`, every column is brought to the same light, as brushed metal has it.
pub(crate) fn seamless(image: &Picture, brushed: bool) -> Result<Picture> {
    if image.mode != Mode::RGB {
        return Err(PilError::BadMode);
    }
    let side = SIDE + SIDE / 4;
    let painted = resize(image, (side, side), "LANCZOS", None, None)?;
    let data = painted.data.iter().map(|&value| f32::from(value)).collect();
    drop(painted);
    let mut field = Field { rows: side as usize, columns: side as usize, data };
    // Broad reflections go before joining: a highlight would repeat across the floor.
    let small = resize(&convert::convert(image, Mode::L)?, (6, 6), "BILINEAR", None, None)?;
    let pool = resize(&small, (side, side), "BICUBIC", None, None)?;
    let level = mean(pool.data.len(), &|at| f32::from(pool.data[at]));
    for (pixel, &light) in field.data.as_chunks_mut::<3>().0.iter_mut().zip(&pool.data) {
        for value in pixel {
            *value -= f32::from(light) - level;
        }
    }
    if brushed {
        let stride = field.columns * 3;
        let mut sums = field.data[..stride].to_vec();
        for row in field.data.chunks_exact(stride).skip(1) {
            for (sum, value) in sums.iter_mut().zip(row) {
                *sum += value;
            }
        }
        for sum in &mut sums {
            *sum = *sum / field.rows as f32 - 145.0;
        }
        for row in field.data.chunks_exact_mut(stride) {
            for (value, sum) in row.iter_mut().zip(&sums) {
                *value -= sum;
            }
        }
    }
    let wide = field.join(false);
    let mut turned = field.turned(wide);
    let high = turned.join(true);
    let mut joined = turned.turned(high);
    // The second cut can meet the first at different places; only their edge pixels are brought together.
    joined.close(false);
    joined.close(true);
    let data = joined.data.iter().map(|&value| value.round_ties_even().clamp(0.0, 255.0) as u8).collect();
    let tile = Picture::new(Mode::RGB, joined.columns as u32, joined.rows as u32, data)?;
    resize(&tile, (SIDE, SIDE), "LANCZOS", None, None)
}

/// `postcard.mat`: how far bare paper reaches in from the left, top, right and bottom of an `RGB` picture: lines of the
/// one colour that the corners have.
pub(crate) fn mat(pic: &Picture) -> Result<[usize; 4]> {
    if pic.mode != Mode::RGB {
        return Err(PilError::BadMode);
    }
    let (width, height) = (pic.width as usize, pic.height as usize);
    // What reaches farther in than a sixth is a sky.
    let (k, deepest) = (height / 64, height / 6);
    // Under 64 rows numpy takes the median of nothing, and nothing is bare.
    if k == 0 || width == 0 {
        return Ok([0; 4]);
    }
    let pixel = |x: usize, y: usize| {
        let at = (y * width + x) * 3;
        [pic.data[at], pic.data[at + 1], pic.data[at + 2]]
    };
    let across = [0..k.min(width), width - k.min(width)..width];
    let down = [0..k, height - k..height];
    let mut corners = [[0.0_f32; 3]; 4];
    for (corner, out) in corners.iter_mut().enumerate() {
        let mut counts = [[0_u64; 256]; 3];
        for y in down[corner / 2].clone() {
            for x in across[corner % 2].clone() {
                for (count, value) in counts.iter_mut().zip(pixel(x, y)) {
                    count[usize::from(value)] += 1;
                }
            }
        }
        *out = counts.map(|count| median(&count));
    }
    let tone: [f32; 3] = std::array::from_fn(|band| {
        let mut values = corners.map(|corner| corner[band]);
        values.sort_by(f32::total_cmp);
        (values[1] + values[2]) / 2.0
    });
    let apart = |colour: [f32; 3]| colour.iter().zip(tone).map(|(value, tone)| (value - tone).abs()).fold(0.0, f32::max);
    let mut off = corners.map(apart);
    off.sort_by(f32::total_cmp);
    // One corner may be painted over.
    if off[2] > 30.0 {
        return Ok([0; 4]);
    }
    let mut columns = vec![0_usize; width];
    let mut rows = vec![0_usize; height];
    for (row, line) in rows.iter_mut().zip(pic.data.chunks_exact(width * 3)) {
        for (column, &[r, g, b]) in columns.iter_mut().zip(line.as_chunks::<3>().0) {
            if apart([f32::from(r), f32::from(g), f32::from(b)]) < 26.0 {
                *row += 1;
                *column += 1;
            }
        }
    }
    // How many lines from this end on are bare for more than four fifths.
    fn bare<'a>(lines: impl Iterator<Item = &'a usize>, length: usize) -> usize {
        lines.take_while(|&&count| count as f64 / length as f64 > 0.8).count()
    }
    let found =
        [bare(columns.iter(), height), bare(rows.iter(), width), bare(columns.iter().rev(), height), bare(rows.iter().rev(), width)];
    let around = found.map(|depth| if depth <= deepest { depth } else { 0 });
    // An even sky lies along one side only.
    let framed = around[0] > 0 && around[2] > 0 || around[1] > 0 && around[3] > 0;
    Ok(if framed { around } else { [0; 4] })
}

/// `postcard.endless`: the painting without its edge, so that the landscape goes on beyond every side of the screen.
pub(crate) fn endless(image: &Picture) -> Result<Picture> {
    let (width, height) = (image.width as usize, image.height as usize);
    // The same all around: paper under a pale sky is not told from it, and paint is uneven where it ends.
    let cut = (mat(image)?.into_iter().max().unwrap_or(0) + width / 50).max(width / 40);
    if cut * 2 > width || cut * 2 > height {
        return Err(PilError::BadSize);
    }
    // Nothing is left, and Pillow makes black of nothing.
    if cut * 2 == width || cut * 2 == height {
        return Picture::zeros(Mode::RGB, image.width, image.height);
    }
    let cut = cut as i32;
    let inner = geometry::crop(image, (cut, cut, image.width as i32 - cut, image.height as i32 - cut))?;
    if mat(&inner)?.into_iter().any(|depth| depth > 4) {
        return Err(PilError::Framed);
    }
    resize(&inner, (image.width, image.height), "LANCZOS", None, None)
}
