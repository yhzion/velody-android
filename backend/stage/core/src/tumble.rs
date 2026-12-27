//! Things that fall, stack, push and are blown about: rigid bodies in two dimensions, made for letters.
//!
//! Units are CSS pixels and seconds, y grows downwards. A tick is 1/60 s and depends on nothing but the tick before and on what
//! was put in, so the same song gives the same heap. Nothing is allocated.
use core::cell::UnsafeCell;

const MOST: usize = 72;
const HULLS: usize = 3;
const CORNERS: usize = 8;
const CONTACTS: usize = 768;
const BOXES: usize = 24;
const BALLS: usize = 16;
const TICK: f64 = 1.0 / 60.0;
const STEPS: usize = 2;
const ROUNDS: usize = 5;
const SLOP: f64 = 0.6;
const FAST: f64 = 5200.0;
const ALL: usize = MOST * HULLS * CORNERS;
const ASLEEP: f64 = 0.5;

type Row = [f64; MOST];

/// The columns that the page sees, in this order; `column` gives the address of each.
#[repr(C)]
struct World {
    x: Row,
    y: Row,
    a: Row,
    vx: Row,
    vy: Row,
    w: Row,
    im: Row,
    ii: Row,
    reach: Row,
    bounce: Row,
    grip: Row,
    drag: Row,
    gx: Row,
    gy: Row,
    wx: Row,
    wy: Row,
    px: Row,
    py: Row,
    pull: Row,
    level: Row,
    still: Row,
    used: Row,
    tie: Row,
    tie_length: Row,
    hulls: Row,
    edges: [f64; 4],          // floor, top, left, right; NaN where there is none
    boxes: [[f64; BOXES]; 6], // x y w h vx vy
    balls: [[f64; BALLS]; 5], // x y r vx vy
    shape: [f64; HULLS * CORNERS * 2], // the page writes the hulls of a new body here
    corners: [f64; HULLS],
    // and what is only for this module
    n: [usize; MOST * HULLS],
    lx: [f64; ALL],
    ly: [f64; ALL],
    qx: [f64; ALL],
    qy: [f64; ALL],
    nx: [f64; ALL],
    ny: [f64; ALL],
    touches: [Touch; CONTACTS],
    touching: usize,
    nboxes: usize,
    nballs: usize,
    tick: u32,
}

#[derive(Clone, Copy)]
struct Touch {
    a: usize,
    b: usize, // b is NOBODY for what does not give way
    x: f64,
    y: f64,
    nx: f64,
    ny: f64,
    depth: f64,
    vx: f64,
    vy: f64,
    jn: f64,
    jt: f64,
    mn: f64,
    mt: f64,
    bias: f64,
    mu: f64,
}
const NOBODY: usize = usize::MAX;
const NONE: Touch = Touch {
    a: 0,
    b: NOBODY,
    x: 0.,
    y: 0.,
    nx: 0.,
    ny: 0.,
    depth: 0.,
    vx: 0.,
    vy: 0.,
    jn: 0.,
    jt: 0.,
    mn: 0.,
    mt: 0.,
    bias: 0.,
    mu: 0.,
};

struct Only(UnsafeCell<World>);
// SAFETY: a page has one thread for this module; no exported call runs beside another.
unsafe impl Sync for Only {}
// Every column is a number, and a world of zeros is an empty one; `clear` sets what is not zero.
static WORLD: Only = Only(UnsafeCell::new(
    // SAFETY: World is plain data and all zeroes is its empty state; `clear` sets what is not zero.
    unsafe { core::mem::zeroed() },
));

fn world() -> &'static mut World {
    // SAFETY: the exported functions are called one after another from one thread and none calls another.
    unsafe { &mut *WORLD.0.get() }
}

/// Where a column begins: 0 to 24 those of the bodies, then edges, boxes, balls, shape, corners.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn column(k: usize) -> *const f64 {
    let w = world();
    match k {
        0..=24 => (&raw const w.x).cast::<f64>().wrapping_add(k * MOST),
        25 => w.edges.as_ptr(),
        26 => w.boxes.as_ptr().cast(),
        27 => w.balls.as_ptr().cast(),
        28 => w.shape.as_ptr(),
        _ => w.corners.as_ptr(),
    }
}

#[unsafe(no_mangle)]
pub(crate) extern "C" fn clear() {
    let w = world();
    w.used = [0.; MOST];
    w.tie = [-1.; MOST];
    w.edges = [f64::NAN; 4];
}

/// A new body from the hulls in `shape`, `count` of them with `corners` corners each. Returns its number, or -1.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn add(count: usize, x: f64, y: f64, a: f64, density: f64) -> i32 {
    let w = world();
    let Some(i) = w.used.iter().position(|&u| u == 0.) else {
        return -1;
    };
    let (mut mass, mut inertia, mut reach) = (0., 0., 1f64);
    let count = count.min(HULLS);
    for h in 0..count {
        let s = &w.shape[h * CORNERS * 2..][..CORNERS * 2];
        let n = (w.corners[h] as usize).min(CORNERS);
        let turned: f64 = (0..n)
            .map(|k| {
                let q = (k + 1) % n;
                s[k * 2] * s[q * 2 + 1] - s[q * 2] * s[k * 2 + 1]
            })
            .sum();
        let at = (i * HULLS + h) * CORNERS;
        w.n[i * HULLS + h] = n;
        for k in 0..n {
            let q = if turned > 0. { k } else { n - 1 - k }; // all the same way round
            (w.lx[at + k], w.ly[at + k]) = (s[q * 2], s[q * 2 + 1]);
            reach = reach.max(s[q * 2].hypot(s[q * 2 + 1]));
        }
        let m = turned.abs() / 2. * density;
        mass += m;
        inertia += m * reach * reach * 0.4;
    }
    w.used[i] = 1.;
    w.hulls[i] = count as f64;
    (w.x[i], w.y[i], w.a[i]) = (x, y, a);
    (w.vx[i], w.vy[i], w.w[i], w.still[i]) = (0., 0., 0., 0.);
    (w.im[i], w.ii[i], w.reach[i]) = (1. / mass.max(1.), 1. / inertia.max(1.), reach);
    (w.bounce[i], w.grip[i], w.drag[i]) = (0.2, 0.5, 0.1);
    (
        w.gx[i], w.gy[i], w.wx[i], w.wy[i], w.pull[i], w.level[i], w.tie[i],
    ) = (0., 2400., 0., 0., 0., f64::INFINITY, -1.);
    w.place(i);
    i as i32
}

/// A blow in one point: everything near is thrown away from it, and along (dx, dy).
#[unsafe(no_mangle)]
pub(crate) extern "C" fn shock(x: f64, y: f64, radius: f64, power: f64, dx: f64, dy: f64) {
    let w = world();
    for i in 0..MOST {
        if w.used[i] == 0. {
            continue;
        }
        let (ax, ay) = (w.x[i] - x, w.y[i] - y);
        let l = ax.hypot(ay).max(1.);
        let k = 1. - l / radius;
        if k <= 0. {
            continue;
        }
        w.still[i] = 0.;
        w.vx[i] += ax / l * power * k + dx * k;
        w.vy[i] += ay / l * power * k + dy * k;
        w.w[i] += (((i * 7919) % 13) as f64 / 6. - 1.) * (power / 420.) * k;
    }
}

#[unsafe(no_mangle)]
pub(crate) extern "C" fn step(boxes: usize, balls: usize, tick: u32) {
    let w = world();
    (w.nboxes, w.nballs) = (boxes.min(BOXES), balls.min(BALLS));
    w.tick = tick; // of the song: gusts come where they came before
    w.step();
}

impl World {
    /// The corners and edges of a body where it is now.
    fn place(&mut self, i: usize) {
        let (s, c) = self.a[i].sin_cos();
        let (x, y) = (self.x[i], self.y[i]);
        for h in 0..self.hulls[i] as usize {
            let at = (i * HULLS + h) * CORNERS;
            let n = self.n[i * HULLS + h];
            for k in at..at + n {
                self.qx[k] = x + self.lx[k] * c - self.ly[k] * s;
                self.qy[k] = y + self.lx[k] * s + self.ly[k] * c;
            }
            for k in 0..n {
                let (p, q) = (at + k, at + (k + 1) % n);
                let (ex, ey) = (self.qx[q] - self.qx[p], self.qy[q] - self.qy[p]);
                let l = (ex * ex + ey * ey).sqrt().max(1e-9);
                (self.nx[p], self.ny[p]) = (ey / l, -ex / l);
            }
        }
    }

    /// The normal points from a to b.
    #[allow(
        clippy::too_many_arguments,
        reason = "the solver step takes the world state columns it updates"
    )]
    fn touch(
        &mut self,
        a: usize,
        b: usize,
        x: f64,
        y: f64,
        nx: f64,
        ny: f64,
        depth: f64,
        vx: f64,
        vy: f64,
    ) {
        if self.touching < CONTACTS {
            self.touches[self.touching] = Touch {
                a,
                b,
                x,
                y,
                nx,
                ny,
                depth,
                vx,
                vy,
                ..NONE
            };
            self.touching += 1;
        }
    }

    /// The edge of one hull from which another one is farthest, and how far.
    fn deepest(&self, p: usize, np: usize, q: usize, nq: usize) -> (f64, usize) {
        let (mut best, mut edge) = (f64::NEG_INFINITY, p);
        for k in p..p + np {
            let (x, y, nx, ny) = (self.qx[k], self.qy[k], self.nx[k], self.ny[k]);
            let mut least = f64::INFINITY;
            for m in q..q + nq {
                least = least.min((self.qx[m] - x) * nx + (self.qy[m] - y) * ny);
            }
            if least > best {
                (best, edge) = (least, k);
                if best > 0. {
                    break;
                }
            }
        }
        (best, edge)
    }

    /// Two convex hulls: up to two points in which they press on each other.
    fn meet(&mut self, i: usize, hi: usize, j: usize, hj: usize) {
        let (a, b) = ((i * HULLS + hi) * CORNERS, (j * HULLS + hj) * CORNERS);
        let (na, nb) = (self.n[i * HULLS + hi], self.n[j * HULLS + hj]);
        let (da, ea) = self.deepest(a, na, b, nb);
        if da > 0. {
            return;
        }
        let (db, eb) = self.deepest(b, nb, a, na);
        if db > 0. {
            return;
        }
        let ((a, na, b, nb, e), first, second) = if db > da + 0.4 {
            ((b, nb, a, na, eb), j, i)
        } else {
            ((a, na, b, nb, ea), i, j)
        };
        let (rx, ry) = (self.nx[e], self.ny[e]);
        let far = (b..b + nb)
            .min_by(|&p, &q| {
                (self.nx[p] * rx + self.ny[p] * ry).total_cmp(&(self.nx[q] * rx + self.ny[q] * ry))
            })
            .unwrap_or(b); // the edge that faces it
        let (e2, far2) = (a + (e - a + 1) % na, b + (far - b + 1) % nb);
        let (tx, ty) = (-ry, rx);
        let (lo, hi) = (
            self.qx[e] * tx + self.qy[e] * ty,
            self.qx[e2] * tx + self.qy[e2] * ty,
        );
        let (from, to) = (lo.min(hi), lo.max(hi));
        let (mut p, mut q) = ((self.qx[far], self.qy[far]), (self.qx[far2], self.qy[far2]));
        let (mut t1, mut t2) = (p.0 * tx + p.1 * ty, q.0 * tx + q.1 * ty);
        if t1 > t2 {
            (p, q, t1, t2) = (q, p, t2, t1);
        }
        let run = (t2 - t1).max(1e-9);
        let k1 = ((from.max(t1) - t1) / run).clamp(0., 1.);
        let k2 = ((to.min(t2) - t1) / run).clamp(0., 1.);
        for (n, at) in [k1, k2].into_iter().enumerate() {
            if n == 1 && k2 - k1 < 1e-6 {
                break;
            }
            let (x, y) = (p.0 + (q.0 - p.0) * at, p.1 + (q.1 - p.1) * at);
            let depth = -((x - self.qx[e]) * rx + (y - self.qy[e]) * ry);
            if depth > 0. {
                self.touch(first, second, x, y, rx, ry, depth, 0., 0.);
            }
        }
    }

    /// Everything that touches, for this tick.
    fn look(&mut self) {
        self.touching = 0;
        let edges = self.edges;
        for i in 0..MOST {
            if self.used[i] == 0. {
                continue;
            }
            let sleeps = self.still[i] > ASLEEP;
            let (x, y, r) = (self.x[i], self.y[i], self.reach[i]);
            for h in 0..self.hulls[i] as usize {
                let at = (i * HULLS + h) * CORNERS;
                let n = self.n[i * HULLS + h];
                self.wall(i, at, n, edges[0], 1., 0., -1.);
                self.wall(i, at, n, edges[1], -1., 0., 1.);
                if self.wx[i] == 0. {
                    // the wind blows things out of the picture
                    self.wall(i, at, n, edges[2], -1., 1., 0.);
                    self.wall(i, at, n, edges[3], 1., -1., 0.);
                }
                for k in 0..self.nboxes {
                    self.block(i, at, n, k);
                }
                for k in 0..self.nballs {
                    self.ball(i, at, n, k);
                }
            }
            for j in i + 1..MOST {
                if self.used[j] == 0. || (sleeps && self.still[j] > ASLEEP) {
                    continue;
                }
                let (all, dx, dy) = (r + self.reach[j], x - self.x[j], y - self.y[j]);
                if dx * dx + dy * dy >= all * all {
                    continue;
                }
                for a in 0..self.hulls[i] as usize {
                    for b in 0..self.hulls[j] as usize {
                        self.meet(i, a, j, b);
                    }
                }
            }
        }
    }

    /// An edge of the world; `side` is 1 when what is beyond it is larger.
    #[allow(
        clippy::too_many_arguments,
        reason = "the solver step takes the world state columns it updates"
    )]
    fn wall(&mut self, i: usize, at: usize, n: usize, limit: f64, side: f64, ix: f64, iy: f64) {
        if limit.is_nan() {
            return;
        }
        let upright = iy == 0.;
        if ((if upright { self.x[i] } else { self.y[i] }) + side * self.reach[i] - limit) * side
            < 0.
        {
            return;
        }
        for k in at..at + n {
            let depth = ((if upright { self.qx[k] } else { self.qy[k] }) - limit) * side;
            if depth > 0. {
                self.touch(i, NOBODY, self.qx[k], self.qy[k], -ix, -iy, depth, 0., 0.);
            }
        }
    }

    /// A box that stands or moves by itself: a word that is being read.
    fn block(&mut self, i: usize, at: usize, n: usize, k: usize) {
        let [x, y, w, h, vx, vy] = core::array::from_fn(|c| self.boxes[c][k]);
        if (self.x[i] - x).abs() > w / 2. + self.reach[i]
            || (self.y[i] - y).abs() > h / 2. + self.reach[i]
        {
            return;
        }
        let (mut x0, mut x1, mut y0, mut y1) = (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        );
        for q in at..at + n {
            x0 = x0.min(self.qx[q]);
            x1 = x1.max(self.qx[q]);
            y0 = y0.min(self.qy[q]);
            y1 = y1.max(self.qy[q]);
        }
        let sides = [
            x0 - (x + w / 2.),
            x - w / 2. - x1,
            y0 - (y + h / 2.),
            y - h / 2. - y1,
        ]; // it is right, left, below, above
        let mut side = 0;
        for q in 0..4 {
            if sides[q] > 0. {
                return;
            }
            if sides[q] > sides[side] {
                side = q;
            }
        }
        if (at..at + n).any(|q| {
            (x - self.qx[q]) * self.nx[q] + (y - self.qy[q]) * self.ny[q]
                - self.nx[q].abs() * w / 2.
                - self.ny[q].abs() * h / 2.
                > 0.
        }) {
            return;
        }
        let (mx, my) = [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)][side];
        let deep = -sides[side];
        let mut count = 0;
        for q in at..at + n {
            let d = match side {
                0 => x + w / 2. - self.qx[q],
                1 => self.qx[q] - (x - w / 2.),
                2 => y + h / 2. - self.qy[q],
                _ => self.qy[q] - (y - h / 2.),
            };
            if d > deep - 1.5 && count < 2 {
                self.touch(i, NOBODY, self.qx[q], self.qy[q], mx, my, d, vx, vy);
                count += 1;
            }
        }
    }

    /// A circle that moves by itself: a part of Velody.
    fn ball(&mut self, i: usize, at: usize, n: usize, k: usize) {
        let [x, y, r, vx, vy] = core::array::from_fn(|c| self.balls[c][k]);
        let (dx, dy, all) = (x - self.x[i], y - self.y[i], r + self.reach[i]);
        if r <= 0. || dx * dx + dy * dy > all * all {
            return;
        }
        let (mut best, mut e) = (f64::NEG_INFINITY, at);
        for q in at..at + n {
            let d = (x - self.qx[q]) * self.nx[q] + (y - self.qy[q]) * self.ny[q];
            if d > best {
                (best, e) = (d, q);
            }
        }
        let f = at + (e - at + 1) % n;
        let (ex, ey) = (self.qx[f] - self.qx[e], self.qy[f] - self.qy[e]);
        let t = (((x - self.qx[e]) * ex + (y - self.qy[e]) * ey) / (ex * ex + ey * ey).max(1e-9))
            .clamp(0., 1.);
        let (cx, cy) = (self.qx[e] + ex * t, self.qy[e] + ey * t);
        let (mx, my) = (x - cx, y - cy);
        let l = mx.hypot(my).max(1e-9);
        if best <= 0. {
            // she stands in the middle of it
            self.touch(i, NOBODY, cx, cy, self.nx[e], self.ny[e], r - best, vx, vy);
        } else if l <= r {
            self.touch(i, NOBODY, cx, cy, mx / l, my / l, r - l, vx, vy);
        }
    }

    fn step(&mut self) {
        let time = self.tick as f64 * TICK;
        for i in 0..MOST {
            if self.used[i] != 0. && self.still[i] <= ASLEEP {
                self.place(i);
            }
        }
        self.look();
        self.ready();
        let dt = TICK / STEPS as f64;
        for _ in 0..STEPS {
            for i in 0..MOST {
                if self.used[i] != 0. && self.still[i] <= ASLEEP {
                    self.drive(i, time, dt);
                }
            }
            for round in 0..ROUNDS {
                for k in 0..self.touching {
                    self.press(k);
                }
                if round % 2 == 0 {
                    for i in 0..MOST {
                        if self.used[i] != 0. && self.tie[i] >= 0. {
                            self.hang(i);
                        }
                    }
                }
            }
            for i in 0..MOST {
                if self.used[i] != 0. && self.still[i] <= ASLEEP {
                    self.x[i] += self.vx[i] * dt;
                    self.y[i] += self.vy[i] * dt;
                    self.a[i] += self.w[i] * dt;
                }
            }
        }
        let [floor, top, left, right] = self.edges;
        for i in 0..MOST {
            if self.used[i] == 0. {
                continue;
            }
            // However many press on it, nothing is squeezed out of the world.
            self.y[i] = self.y[i].min(floor).max(top);
            if self.wx[i] == 0. {
                self.x[i] = self.x[i].min(right).max(left);
            }
            if self.still[i] <= ASLEEP {
                let slow = self.vx[i].abs() + self.vy[i].abs() < 16. && self.w[i].abs() < 0.18;
                self.still[i] = if slow { self.still[i] + TICK } else { 0. };
            }
            if self.still[i] > ASLEEP {
                (self.vx[i], self.vy[i], self.w[i]) = (0., 0., 0.);
            }
        }
    }

    /// Masses and speeds in every point of contact; what presses wakes what sleeps.
    fn ready(&mut self) {
        for k in 0..self.touching {
            let t = self.touches[k];
            let force = |n: usize| self.vx[n].abs() + self.vy[n].abs() > 60.;
            if t.b != NOBODY {
                let (wakes_a, wakes_b) = (force(t.b), force(t.a));
                if self.still[t.a] > ASLEEP && wakes_a {
                    self.still[t.a] = 0.;
                }
                if self.still[t.b] > ASLEEP && wakes_b {
                    self.still[t.b] = 0.;
                }
            } else if t.vx.abs() + t.vy.abs() > 8. || t.depth > 4. {
                self.still[t.a] = 0.;
            }
        }
        for k in 0..self.touching {
            let mut t = self.touches[k];
            let p = t.a;
            let (rax, ray) = (t.x - self.x[p], t.y - self.y[p]);
            let (can, cat) = (rax * t.ny - ray * t.nx, rax * t.nx + ray * t.ny);
            let (mut kn, mut kt) = (
                self.im[p] + self.ii[p] * can * can,
                self.im[p] + self.ii[p] * cat * cat,
            );
            let (mut ox, mut oy, mut e, mut mu) = (t.vx, t.vy, self.bounce[p], self.grip[p]);
            if t.b != NOBODY {
                let q = t.b;
                let (rbx, rby) = (t.x - self.x[q], t.y - self.y[q]);
                let (cbn, cbt) = (rbx * t.ny - rby * t.nx, rbx * t.nx + rby * t.ny);
                kn += self.im[q] + self.ii[q] * cbn * cbn;
                kt += self.im[q] + self.ii[q] * cbt * cbt;
                (ox, oy) = (self.vx[q] - self.w[q] * rby, self.vy[q] + self.w[q] * rbx);
                e = e.max(self.bounce[q]);
                mu = (mu * self.grip[q]).sqrt();
            }
            (t.mn, t.mt, t.mu) = (1. / kn, 1. / kt, mu);
            let near = (ox - self.vx[p] + self.w[p] * ray) * t.nx
                + (oy - self.vy[p] - self.w[p] * rax) * t.ny; // below zero they come closer
            t.bias = ((t.depth - SLOP).max(0.) * 0.22 / TICK).min(900.)
                + if near < -90. { -near * e } else { 0. };
            self.touches[k] = t;
        }
    }

    /// Weight, water, wind and whatever draws a body.
    fn drive(&mut self, i: usize, time: f64, dt: f64) {
        let (x, y) = (self.x[i], self.y[i]);
        let (mut ax, mut ay, mut d) = (self.gx[i], self.gy[i], self.drag[i]);
        if self.pull[i] != 0. {
            let (dx, dy) = (self.px[i] - x, self.py[i] - y);
            let l = dx.hypot(dy) + 40.;
            ax += dx / l * self.pull[i];
            ay += dy / l * self.pull[i];
        }
        let under = (y - self.level[i]) / self.reach[i] + 0.5;
        if under > 0. {
            ay -= 4200. * under.min(1.) + (time * 1.9 + x * 0.012).sin() * 260.;
            d += 2.6 * under.min(1.);
        }
        let n = i as f64;
        let (wx, wy) = (self.wx[i], self.wy[i]);
        if wx != 0. || wy != 0. {
            // gusts that differ from place to place
            let g = 0.55
                + 0.45 * (time * 1.7 + x * 0.004).sin()
                + 0.35 * (time * 3.1 + y * 0.011 + n).sin();
            ax += (wx * g - self.vx[i]) * 1.6;
            ay += (wy * g - self.vy[i]) * 1.2
                + (time * 2.3 + n * 1.9 + x * 0.006).sin() * wx.abs() * 0.5;
            self.w[i] += (time * 2.9 + n * 2.4).sin() * wx.abs() * 0.012 * dt;
        }
        let k = (-d * dt).exp();
        self.vx[i] = ((self.vx[i] + ax * dt) * k).clamp(-FAST, FAST);
        self.vy[i] = ((self.vy[i] + ay * dt) * k).clamp(-FAST, FAST);
        self.w[i] = (self.w[i] * (-(d + 0.25) * dt).exp()).clamp(-26., 26.);
    }

    fn press(&mut self, k: usize) {
        let mut t = self.touches[k];
        let (p, q) = (t.a, t.b);
        let ap = self.still[p] <= ASLEEP;
        let aq = q != NOBODY && self.still[q] <= ASLEEP; // one that sleeps is a rock
        if !ap && !aq {
            return;
        }
        let (rax, ray) = (t.x - self.x[p], t.y - self.y[p]);
        let (mut rbx, mut rby, mut ox, mut oy) = (0., 0., t.vx, t.vy);
        if q != NOBODY {
            (rbx, rby) = (t.x - self.x[q], t.y - self.y[q]);
            (ox, oy) = (self.vx[q] - self.w[q] * rby, self.vy[q] + self.w[q] * rbx);
        }
        let (dx, dy) = (
            ox - self.vx[p] + self.w[p] * ray,
            oy - self.vy[p] - self.w[p] * rax,
        );
        let was = t.jn;
        t.jn = (was + (t.bias - (dx * t.nx + dy * t.ny)) * t.mn).max(0.);
        let jn = t.jn - was;
        let (tx, ty) = (-t.ny, t.nx);
        let most = t.jn * t.mu;
        let slid = t.jt;
        t.jt = (slid - (dx * tx + dy * ty) * t.mt).clamp(-most, most);
        let jt = t.jt - slid;
        let (ix, iy) = (t.nx * jn + tx * jt, t.ny * jn + ty * jt);
        if ap {
            self.vx[p] -= ix * self.im[p];
            self.vy[p] -= iy * self.im[p];
            self.w[p] -= (rax * iy - ray * ix) * self.ii[p];
        }
        if aq {
            self.vx[q] += ix * self.im[q];
            self.vy[q] += iy * self.im[q];
            self.w[q] += (rbx * iy - rby * ix) * self.ii[q];
        }
        (self.touches[k].jn, self.touches[k].jt) = (t.jn, t.jt);
    }

    /// A thread to another body: it can be slack, never longer.
    fn hang(&mut self, i: usize) {
        let j = self.tie[i] as usize;
        if self.used[j] == 0. {
            return;
        }
        let (dx, dy) = (self.x[j] - self.x[i], self.y[j] - self.y[i]);
        let l = dx.hypot(dy).max(1.);
        let over = l - self.tie_length[i];
        if over <= 0. {
            return;
        }
        let (nx, ny) = (dx / l, dy / l);
        let apart = (self.vx[j] - self.vx[i]) * nx + (self.vy[j] - self.vy[i]) * ny;
        let p = (apart + over * 9.).max(0.) / (self.im[i] + self.im[j]);
        self.vx[i] += nx * p * self.im[i];
        self.vy[i] += ny * p * self.im[i];
        self.vx[j] -= nx * p * self.im[j];
        self.vy[j] -= ny * p * self.im[j];
        (self.still[i], self.still[j]) = (0., 0.);
    }
}
