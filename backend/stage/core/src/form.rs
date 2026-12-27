//! The liquid form Velody takes from a drawing, for `web/liquid.js`: how far every cell of a small grid is from the edge of what covers it, and
//! how high a liquid would stand there. The page keeps the numbers of its forms and lays them in here to be worked on. Nothing is allocated.
use core::cell::UnsafeCell;

const GRID: usize = 96; // cells on a side, as in web/liquid.js
const CELL: f32 = 300. / GRID as f32; // in her units
const ALL: usize = GRID * GRID;
const FAR: f32 = 1e10;
const PULL: f32 = 1.85; // a cell goes further than to where it belongs, so that the whole settles sooner

struct Work {
    cover: [f32; ALL],                // 0..1 per cell
    form: [[f32; 2]; ALL + 2 * GRID], // distance and height; a row of nothing before and after, because a drawing may reach the end of the grid
    outline: [[f32; 2]; ALL],         // what she looks like at this moment, on her way to a form
    speed: [[f32; 2]; ALL],
    out: [f32; ALL],
    inn: [f32; ALL],
    runs: [[u16; 2]; ALL / 2 + GRID], // cells side by side that are inside, from and to
}

struct Only(UnsafeCell<Work>);
// SAFETY: a page has one thread for its instance; no exported call runs beside another.
unsafe impl Sync for Only {}
static WORK: Only = Only(UnsafeCell::new(
    // SAFETY: Work is plain data and all zeroes is its empty state; each call fills what it reads first.
    unsafe { core::mem::zeroed() },
));

fn work() -> &'static mut Work {
    // SAFETY: the exported functions are called one after another from one thread and none calls another.
    unsafe { &mut *WORK.0.get() }
}

/// Where the page writes what is covered.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn cover() -> *const f32 {
    work().cover.as_ptr()
}

/// Where a form lies while it is worked on.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn form() -> *const [f32; 2] {
    work().form[GRID..].as_ptr()
}

#[unsafe(no_mangle)]
pub(crate) extern "C" fn outline() -> *const [f32; 2] {
    work().outline.as_ptr()
}

#[unsafe(no_mangle)]
pub(crate) extern "C" fn speed() -> *const [f32; 2] {
    work().speed.as_ptr()
}

/// Squares of distances along one line of the grid, from what they are at each cell: the lowest of the parabolas that stand there. One that
/// stands at FAR is never the lowest, and a line that is the same everywhere stays as it is.
fn along(g: &mut [f32; ALL], offset: usize, stride: usize) {
    let line = g[offset..].iter().step_by(stride).take(GRID);
    if line.clone().all(|v| *v == g[offset]) {
        return;
    }
    let mut at = [0f32; GRID]; // where the lowest parabolas stand,
    let mut high = [0f32; GRID]; // how high,
    let mut z = [f32::NEG_INFINITY; GRID + 1]; // and from where on each of them is the lowest
    let mut n = 0;
    for q in 0..GRID {
        let f = g[offset + q * stride];
        if f == FAR {
            continue;
        }
        let q = q as f32;
        while n > 0 {
            let (r, e) = (at[n - 1], high[n - 1]);
            let s = (f - e + q * q - r * r) / (q - r) / 2.;
            if s > z[n - 1] {
                z[n] = s;
                break;
            }
            n -= 1;
        }
        (at[n], high[n]) = (q, f);
        n += 1;
    }
    z[n] = f32::INFINITY;
    let mut i = 0;
    for q in 0..GRID {
        let x = q as f32;
        while z[i + 1] < x {
            i += 1;
        }
        let (r, e) = (at[i], high[i]);
        g[offset + q * stride] = e + (x - r) * (x - r);
    }
}

fn distances(g: &mut [f32; ALL]) {
    for x in 0..GRID {
        along(g, x, GRID);
    }
    for y in 0..GRID {
        along(g, y * GRID, 1);
    }
}

/// Makes a form of what is covered; the liquid in it settles by `relax`. Returns how deep it is.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn take_form() -> f64 {
    let w = work();
    for ((&a, out), inn) in w.cover.iter().zip(&mut w.out).zip(&mut w.inn) {
        let e = (0.5 - a) * (0.5 - a);
        *out = if a >= 0.99 {
            0.
        } else if a <= 0.01 {
            FAR
        } else if a < 0.5 {
            e
        } else {
            0.
        };
        *inn = if a >= 0.99 {
            FAR
        } else if a <= 0.01 {
            0.
        } else if a > 0.5 {
            e
        } else {
            0.
        };
    }
    distances(&mut w.out);
    distances(&mut w.inn);
    let form = &mut w.form[GRID..GRID + ALL];
    let mut deepest = 1f32;
    for ((cell, &out), &inn) in form.iter_mut().zip(&w.out).zip(&w.inn) {
        let d = (inn.sqrt() - out.sqrt()) * CELL;
        cell[0] = d;
        deepest = if d > deepest { d } else { deepest };
    }
    for cell in form {
        let d = cell[0] / deepest;
        cell[1] = if d > 0. {
            1. - (1. - d) * (1. - d)
        } else {
            d * 2.
        };
    }
    deepest as f64
}

/// A few sweeps of the membrane equation over the form that lies here. Cells next to the outside see it as an edge at height zero. Returns by how
/// much the heights had to be made smaller, because no form is higher than a round body: a clipped top would show as a contour.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn relax(sweeps: u32, source: f64) -> f64 {
    let w = work();
    let (form, source) = (&mut w.form, source as f32);
    let mut n = 0;
    for y in 1..=GRID {
        let mut from = 0;
        for i in y * GRID..(y + 1) * GRID {
            let inside = form[i][0] > 0.;
            if inside && from == 0 {
                from = i;
            } else if !inside && from > 0 {
                w.runs[n] = [from as u16, i as u16];
                (n, from) = (n + 1, 0);
            }
        }
        if from > 0 {
            w.runs[n] = [from as u16, ((y + 1) * GRID) as u16];
            n += 1;
        }
    }
    let runs = &w.runs[..n];
    for _ in 0..sweeps {
        for &[from, to] in runs {
            let (from, to) = (from as usize, to as usize);
            let mut left = form[from - 1][1];
            for i in from..to {
                // Everything but the cell on the left first: only that one has to be waited for.
                let rest = form[i + 1][1] + form[i - GRID][1] + form[i + GRID][1] + source;
                left = form[i][1] * (1. - PULL) + rest * (PULL / 4.) + left * (PULL / 4.);
                form[i][1] = left;
            }
        }
    }
    let mut peak = 1f32;
    for &[from, to] in runs {
        for cell in &form[from as usize..to as usize] {
            peak = if cell[1] > peak { cell[1] } else { peak };
        }
    }
    if peak > 1. {
        for &[from, to] in runs {
            for cell in &mut form[from as usize..to as usize] {
                cell[1] /= peak;
            }
        }
    }
    peak as f64
}

/// The outline is drawn towards the form that lies here for `h` seconds: `pull` is what a unit of distance adds to the speed, `keep` what is left of
/// the speed. Returns how far it still is from rest.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn flow(pull: f64, keep: f64, h: f64) -> f64 {
    let w = work();
    let (pull, keep, h) = (pull as f32, keep as f32, h as f32);
    let to = w.form[GRID..GRID + ALL].as_flattened();
    let mut still = [0f32; 4];
    for ((at, v), to) in w
        .outline
        .as_flattened_mut()
        .chunks_exact_mut(4)
        .zip(w.speed.as_flattened_mut().chunks_exact_mut(4))
        .zip(to.chunks_exact(4))
    {
        for k in 0..4 {
            v[k] = (v[k] + (to[k] - at[k]) * pull) * keep;
            at[k] += v[k] * h;
            let far = (to[k] - at[k]).abs() + v[k].abs() * 0.05;
            still[k] = if far > still[k] { far } else { still[k] };
        }
    }
    still.into_iter().fold(0., f32::max) as f64
}
