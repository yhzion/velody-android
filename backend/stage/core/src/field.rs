//! How far every point of a letter is from its edge, for `web/field.js`: the page gives the edges of a piece one after another, says to
//! which part of the letter the piece belongs, and takes the finished layer out of this module's memory. Nothing is allocated.
//!
//! The loops are plain ones that the compiler turns into SIMD: no call and no branch in them, and `if` instead of `min` and `max`,
//! which would have to look for what is no number.
use core::cell::UnsafeCell;

const N: usize = 176; // points on a side, as in web/field.js
const S: usize = N * N;
const BAND: f64 = 0.2; // em; beyond it a point is only "far"

struct Work {
    left: f64,
    top: f64,
    scale: f64,      // from thousandths of an em to points
    px: f64,         // em between two points
    reach: f64,      // points in BAND
    near: [f32; S],  // square of the distance to the nearest edge of this piece
    winds: [i32; S], // which way round the edges go, for every point to the right of them
    parts: [[f32; S]; 3],
    layer: [[u16; 4]; S],
}

struct Only(UnsafeCell<Work>);
// SAFETY: a page or a worker has one thread for its instance; no exported call runs beside another.
unsafe impl Sync for Only {}
static WORK: Only = Only(UnsafeCell::new(
    // SAFETY: Work is plain data and all zeroes is its empty state; each call fills what it reads first.
    unsafe { core::mem::zeroed() },
));

fn work() -> &'static mut Work {
    // SAFETY: the exported functions are called one after another from one thread and none calls another.
    unsafe { &mut *WORK.0.get() }
}

/// A new letter around (cx, cy), with half size `half`, in thousandths of an em.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn letter(cx: f64, cy: f64, half: f64) {
    let w = work();
    (w.left, w.top, w.scale) = (cx - half, cy - half, N as f64 / (2. * half));
    w.px = 2. * half / N as f64 / 1000.;
    w.reach = BAND / w.px;
    w.near.fill((w.reach * w.reach) as f32);
    w.winds.fill(0);
    for p in &mut w.parts {
        p.fill(-BAND as f32);
    }
}

/// The points from the first one at or after `a` to the last one at or before `b`.
fn span(a: f64, b: f64) -> core::ops::Range<usize> {
    a.ceil().max(0.) as usize..(b.floor() + 1.).clamp(0., N as f64) as usize
}

/// One edge of the piece, from a to b.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn edge(ax: f64, ay: f64, bx: f64, by: f64) {
    let w = work();
    let [ax, bx] = [ax, bx].map(|v| (v - w.left) * w.scale - 0.5);
    let [ay, by] = [ay, by].map(|v| (v - w.top) * w.scale - 0.5);
    let (dx, dy) = (bx - ax, by - ay);
    let ll = (dx * dx + dy * dy).max(1e-9);
    let (ux, uy) = ((dx / ll) as f32, dy / ll);
    let across = span(ax.min(bx) - w.reach, ax.max(bx) + w.reach);
    let from = (across.start as f64 - ax) as f32; // counted from a, where small numbers are exact
    for y in span(ay.min(by) - w.reach, ay.max(by) + w.reach) {
        let down = y as f64 - ay;
        let (ty, down) = ((down * uy) as f32, down as f32);
        let Some(row) = w.near.get_mut(y * N + across.start..y * N + across.end) else {
            continue;
        };
        for (k, near) in row.iter_mut().enumerate() {
            let x = from + k as i32 as f32;
            let t = x * ux + ty;
            let t = if t < 0. { 0. } else { t };
            let t = if t > 1. { 1. } else { t };
            let (ex, ey) = (dx as f32 * t - x, dy as f32 * t - down);
            let d = ex * ex + ey * ey;
            *near = if d < *near { d } else { *near };
        }
    }
    if dy == 0. {
        return;
    }
    for y in span(ay.min(by), ay.max(by).ceil() - 1.) {
        let x = (ax + (y as f64 - ay) / dy * dx).ceil().max(0.) as usize;
        if x < N {
            w.winds[y * N + x] += if dy > 0. { 1 } else { -1 };
        }
    }
}

/// The edges since the last piece were a whole one, of this part of the letter.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn piece(part: usize) {
    let w = work();
    let (px, far) = (w.px as f32, (w.reach * w.reach) as f32);
    for ((near, winds), out) in w
        .near
        .chunks_exact_mut(N)
        .zip(w.winds.chunks_exact_mut(N))
        .zip(w.parts[part].chunks_exact_mut(N))
    {
        let mut wind = 0;
        for v in winds.iter_mut() {
            wind += *v;
            *v = wind;
        }
        for ((near, wind), out) in near.iter_mut().zip(winds).zip(out) {
            let d = near.sqrt() * px;
            let d = if d > BAND as f32 { BAND as f32 } else { d };
            let d = if *wind != 0 { d } else { -d };
            *out = if d > *out { d } else { *out };
            (*near, *wind) = (far, 0);
        }
    }
}

/// A half float, cut off and not rounded; what is too small for one is nothing.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let size = (bits & 0x7fff_ffff) >> 13;
    let size = if size < 113 << 10 {
        0
    } else {
        size - (112 << 10)
    };
    ((bits >> 16 & 0x8000) | size) as u16
}

/// The layer of the letter: red, green and blue are its parts, alpha the whole.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn layer() -> *const [u16; 4] {
    let w = work();
    let [r, g, b] = &w.parts;
    for (out, ((&r, &g), &b)) in w.layer.iter_mut().zip(r.iter().zip(g).zip(b)) {
        let a = if r > g { r } else { g };
        let a = if a > b { a } else { b };
        *out = [half(r), half(g), half(b), half(a)];
    }
    w.layer.as_ptr()
}
