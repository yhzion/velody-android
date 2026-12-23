// What the space of a song is built from: a few simple parts of matter, put together to forms by whoever describes the place. This file turns
// them into triangles and into boxes that hold up light. It knows no page and no graphics card, so it lives in the worker (bake.js), too.
// Metres, y up. A part is {kind, matter, x, y, z, w, h, d, turn, tilt}: its foot stands at x y z of the form, turned and tilted in degrees.

/** Matters by number, as the shader of space.js knows them. */
export const KINDS = ['plaster', 'stone', 'concrete', 'marble', 'wood', 'metal', 'glass', 'cloth', 'brick', 'tile', 'asphalt', 'sand', 'leaf', 'snow', 'lacquer', 'light', 'paper', 'water', 'windows', 'ice', 'rust', 'glitter', 'grass'];
export const PARTS = ['block', 'post', 'cone', 'ball', 'dome', 'arch', 'ring', 'stair', 'sheet', 'rope', 'gable', 'tree', 'rock', 'crystal', 'disc', 'tube', 'tuft', 'leafs', 'bell', 'bottle', 'cup', 'drop', 'wheel', 'figure'];
export const STRIDE = 40; // bytes of a corner: place 3f, normal and sway 4b, colour 4B, matter glow shine chance 4B, way over the face 2f, light 4H

const TAU = Math.PI * 2;
const FACE = 1.5; // m; larger faces are divided, so that light and shade can lie on them
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);

/** The same number for the same names, 0..1. */
export function chance(a, b = 0, c = 0) {
  let h = (Math.imul(a + 17, 0x9e3779b1) ^ Math.imul(b + 1, 0x85ebca6b) ^ Math.imul(c + 1, 0xc2b2ae35)) >>> 0;
  h = Math.imul(h ^ (h >>> 15), 0x2c1b3c6d);
  h = Math.imul(h ^ (h >>> 12), 0x297a2d39);
  return ((h ^ (h >>> 15)) >>> 0) / 4294967296;
}

/** Soft hills without a direction, about -1..1. */
export function hills(x, z) {
  return (Math.sin(x * 0.071 + 1.3) * Math.cos(z * 0.083 - 0.4) + Math.sin(x * 0.031 - z * 0.043 + 2.1) + 0.5 * Math.sin(x * 0.19 + z * 0.13) * Math.sin(z * 0.17 - 1)) / 2.2;
}

/** Collects triangles. */
export class Mesh {
  constructor(room = 4096) {
    this.n = 0;
    this.grow(room);
    this.place = [1, 0, 0, 0, 0, 1]; // cos sin of the turn, x y z, size
  }

  grow(room) {
    const old = this.bytes;
    this.room = room;
    this.bytes = new Uint8Array(room * STRIDE);
    if (old) this.bytes.set(old);
    this.f = new Float32Array(this.bytes.buffer);
    this.b = new Int8Array(this.bytes.buffer);
    this.s = new Uint16Array(this.bytes.buffer);
  }

  /** What the next corners are made of: {k, r, g, b, glow, shine} and a chance of their own. */
  of(m, seed) {
    this.m = m;
    this.seed = Math.floor(chance(seed, 5) * 255);
  }

  /** One corner in the space of the part; `at` puts the part into the world. */
  corner(x, y, z, nx, ny, nz, u, v, sway = 0) {
    if (this.n >= this.room) this.grow(this.room * 2);
    const { at, m } = this;
    const o = this.n * STRIDE;
    const f = o >> 2;
    this.f[f] = at[0] * x + at[1] * y + at[2] * z + at[9];
    this.f[f + 1] = at[3] * x + at[4] * y + at[5] * z + at[10];
    this.f[f + 2] = at[6] * x + at[7] * y + at[8] * z + at[11];
    const [a, b, c] = [at[0] * nx + at[1] * ny + at[2] * nz, at[3] * nx + at[4] * ny + at[5] * nz, at[6] * nx + at[7] * ny + at[8] * nz];
    const l = 127 / (Math.hypot(a, b, c) || 1);
    this.b[o + 12] = a * l; this.b[o + 13] = b * l; this.b[o + 14] = c * l; this.b[o + 15] = clamp(sway, 0, 1) * 127;
    this.bytes[o + 16] = m.r * 255; this.bytes[o + 17] = m.g * 255; this.bytes[o + 18] = m.b * 255; this.bytes[o + 19] = 255;
    this.bytes[o + 20] = m.k; this.bytes[o + 21] = clamp(m.glow * 32, 0, 255); this.bytes[o + 22] = m.shine * 255; this.bytes[o + 23] = this.seed;
    this.f[f + 6] = u; this.f[f + 7] = v;
    return this.n++;
  }

  /** A flat or bent sheet of corners given by a function of (i, j), as triangles. */
  grid(n, m, corner) {
    const row = (i, j) => corner(i / n, j / m);
    for (let j = 0; j < m; j++) for (let i = 0; i < n; i++) {
      const q = [[i, j], [i + 1, j], [i + 1, j + 1], [i, j], [i + 1, j + 1], [i, j + 1]];
      for (const [a, b] of q) this.corner(...row(a, b));
    }
  }
}

/** A matrix for a part in a form in the world: turned around its foot, tilted sideways, then put where the form stands. */
export function placed(part, item, out = new Float64Array(12)) {
  const k = item.size ?? 1;
  const [a, b] = [((part.turn ?? 0) * Math.PI) / 180, ((part.tilt ?? 0) * Math.PI) / 180];
  const [ca, sa, cb, sb] = [Math.cos(a), Math.sin(a), Math.cos(b), Math.sin(b)];
  // tilt around z, then turn around y
  const m = [ca * cb, -ca * sb, sa, sb, cb, 0, -sa * cb, sa * sb, ca];
  const [c, s] = [Math.cos(item.yaw ?? 0), Math.sin(item.yaw ?? 0)];
  for (let j = 0; j < 3; j++) {
    out[j] = (c * m[j] + s * m[6 + j]) * k;
    out[3 + j] = m[3 + j] * k;
    out[6 + j] = (c * m[6 + j] - s * m[j]) * k;
  }
  out[9] = item.x + (c * part.x + s * part.z) * k;
  out[10] = item.y + part.y * k;
  out[11] = item.z + (c * part.z - s * part.x) * k;
  return out;
}

const cuts = (long) => clamp(Math.ceil(long / FACE), 1, 24);

/** A box with its foot in the middle of the ground; its edges are broken, because no real edge is sharp. */
function block(out, w, h, d, sharp = false) {
  const b = sharp ? 0 : Math.min(0.05, w * 0.12, h * 0.12, d * 0.12);
  const [x, z] = [w / 2, d / 2];
  const [xi, zi, lo, hi] = [x - b, z - b, b, h - b];
  const side = (n, m, f) => out.grid(n, m, f);
  for (const s of [-1, 1]) {
    side(cuts(w), cuts(h), (i, j) => [(i * 2 - 1) * xi, lo + (hi - lo) * j, s * z, 0, 0, s, i * w, j * h]);
    side(cuts(d), cuts(h), (i, j) => [s * x, lo + (hi - lo) * j, (i * 2 - 1) * zi, s, 0, 0, i * d, j * h]);
  }
  side(cuts(w), cuts(d), (i, j) => [(i * 2 - 1) * xi, h, (j * 2 - 1) * zi, 0, 1, 0, i * w, j * d]);
  side(cuts(w), cuts(d), (i, j) => [(i * 2 - 1) * xi, 0, (j * 2 - 1) * zi, 0, -1, 0, i * w, j * d]);
  if (!b) return;
  for (const s of [-1, 1]) {
    for (const t of [-1, 1]) side(1, cuts(h), (i, j) => [s * (i ? xi : x), lo + (hi - lo) * j, t * (i ? z : zi), s, 0, t, i * b, j * h]);
    for (const [y0, y1, n] of [[0, b, -1], [h, hi, 1]]) {
      side(cuts(w), 1, (i, j) => [(i * 2 - 1) * xi, j ? y1 : y0, s * (j ? z : zi), 0, n, s, i * w, j * b]);
      side(cuts(d), 1, (i, j) => [s * (j ? x : xi), j ? y1 : y0, (i * 2 - 1) * zi, s, n, 0, i * d, j * b]);
    }
  }
}

/** Something turned on a lathe: `profile` is a list of [radius 0..1, height], from below. */
function lathe(out, w, d, profile, n, flat = false) {
  let run = 0;
  for (let k = 0; k + 1 < profile.length; k++) {
    const [[r0, y0], [r1, y1]] = [profile[k], profile[k + 1]];
    const long = Math.hypot((r1 - r0) * w * 0.5, y1 - y0);
    const [ny, nr] = [((r0 - r1) * w * 0.5) / (long || 1), (y1 - y0) / (long || 1)];
    const at = run;
    out.grid(n, cuts(long), (i, j) => {
      const a = i * TAU;
      const r = r0 + (r1 - r0) * j;
      const q = flat ? (Math.floor(i * n - (j > 0.5 ? 0 : 0)) + 0.5) * (TAU / n) : a;
      return [Math.cos(a) * r * w * 0.5, y0 + (y1 - y0) * j, Math.sin(a) * r * d * 0.5, Math.cos(flat ? q : a) * nr, ny, Math.sin(flat ? q : a) * nr, (i * TAU * Math.max(w, d)) / 2, at + long * j];
    });
    run += long;
  }
}

/** A bar of w by d along points; round when `n` is more than four. */
function sweep(out, points, w, d, n = 4, closed = false, taper = 0) {
  const last = points.length - (closed ? 0 : 1);
  const at = (k) => points[(k + points.length) % points.length];
  const frames = points.map((p, k) => {
    const [a, b] = [closed || k ? at(k - 1) : p, closed || k < points.length - 1 ? at(k + 1) : p];
    const t = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    const l = Math.hypot(...t) || 1;
    const [tx, ty, tz] = t.map((v) => v / l);
    const side = Math.abs(tz) > 0.95 ? [1, 0, 0] : [0, 0, 1]; // the depth of the bar
    const nx = [ty * side[2] - tz * side[1], tz * side[0] - tx * side[2], tx * side[1] - ty * side[0]];
    const m = Math.hypot(...nx) || 1;
    return [nx.map((v) => v / m), side];
  });
  let run = 0;
  for (let k = 0; k < last; k++) {
    const [p, q] = [at(k), at(k + 1)];
    const [f, g] = [frames[k], frames[(k + 1) % points.length]];
    const long = Math.hypot(q[0] - p[0], q[1] - p[1], q[2] - p[2]);
    const thin = (j) => 1 - taper * ((k + j) / last);
    for (let e = 0; e < n; e++) {
      const angle = (i) => ((e + i) / n) * TAU + (n === 4 ? TAU / 8 : 0);
      const r = n === 4 ? Math.SQRT1_2 : 0.5;
      const mid = angle(0.5);
      out.grid(1, 1, (i, j) => {
        const a = angle(i);
        const [o, [u, v]] = j ? [q, g] : [p, f];
        const [cu, cv] = [Math.cos(a) * r * w * thin(j), Math.sin(a) * r * d * thin(j)];
        const na = n === 4 ? mid : a;
        const nrm = [0, 1, 2].map((c) => u[c] * Math.cos(na) + v[c] * Math.sin(na));
        return [o[0] + u[0] * cu + v[0] * cv, o[1] + u[1] * cu + v[1] * cv, o[2] + u[2] * cu + v[2] * cv, ...nrm, (e + i) * (w + d) * 0.5, run + j * long];
      });
    }
    run += long;
  }
}

const archPoints = (w, h) => {
  const r = Math.min(w / 2, h * 0.7);
  const out = [[-w / 2, 0, 0]];
  for (let k = 0; k <= 14; k++) out.push([-Math.cos((k / 14) * Math.PI) * (w / 2), h - r + Math.sin((k / 14) * Math.PI) * r, 0]);
  out.push([w / 2, 0, 0]);
  return out;
};
const half = (n, r = 1, h = 1, from = 0) => Array.from({ length: n + 1 }, (_, k) => {
  const a = from + ((Math.PI / 2 - from) * k) / n;
  return [Math.cos(a) * r, Math.sin(a) * h];
});

const BUILD = {
  block: (o, p) => block(o, p.w, p.h, p.d),
  post(o, p) {
    const b = Math.min(0.05, p.h * 0.1) ;
    const n = clamp(Math.round(10 + p.w * 8), 12, 32);
    lathe(o, p.w, p.d, [[0, 0], [1 - (2 * b) / p.w, 0], [1, b], [1, p.h - b], [1 - (2 * b) / p.w, p.h], [0, p.h]], n);
  },
  cone: (o, p) => lathe(o, p.w, p.d, [[0, 0], [1, 0], [0.02, p.h]], clamp(Math.round(10 + p.w * 5), 12, 32)),
  ball: (o, p) => lathe(o, p.w, p.d, [...half(8, 1, p.h / 2).reverse().map(([r, y]) => [r, p.h / 2 - y]), ...half(8, 1, p.h / 2).slice(1).map(([r, y]) => [r, p.h / 2 + y])], clamp(Math.round(14 + p.w * 5), 14, 36)),
  dome: (o, p) => lathe(o, p.w, p.d, half(8, 1, p.h), clamp(Math.round(16 + p.w * 2), 16, 48)),
  arch: (o, p) => sweep(o, archPoints(p.w, p.h), Math.max(0.12, Math.min(p.w, p.h) * 0.11), p.d),
  ring(o, p) { // stands upright like a gate; its thickness is a tenth of it, or d
    const n = clamp(Math.round(20 + p.w * 3), 24, 64);
    sweep(o, Array.from({ length: n }, (_, k) => [Math.cos((k / n) * TAU) * (p.w / 2), p.h / 2 + Math.sin((k / n) * TAU) * (p.h / 2), 0]), Math.min(p.d, p.w * 0.2), p.d, 8, true);
  },
  stair(o, p) {
    const n = clamp(Math.round(p.h / 0.18), 2, 60);
    for (let k = 0; k < n; k++) shifted(o, 0, 0, p.d * (0.5 - (k + 0.5) / n), () => block(o, p.w, (p.h * (k + 1)) / n, p.d / n, true));
  },
  sheet(o, p, seed) { // cloth that hangs from its upper edge
    const [n, m] = [clamp(Math.round(p.w * 5), 6, 40), clamp(Math.round(p.h * 1.4), 3, 16)];
    const f = 2.2 + chance(seed, 1);
    const fold = (x, y) => Math.sin(x * f * TAU * 0.5 + chance(seed, 2) * 6) * Math.max(0.05, p.d) * 0.5 * (0.35 + 0.65 * (1 - y / p.h));
    o.grid(n, m, (i, j) => {
      const [x, y] = [(i - 0.5) * p.w, j * p.h];
      return [x, y, fold(x, y), -(fold(x + 0.02, y) - fold(x - 0.02, y)) / 0.04, 0, 1, i * p.w, y, 0.35 * (1 - j)];
    });
  },
  rope: (o, p) => sweep(o, Array.from({ length: 13 }, (_, k) => [(k / 12 - 0.5) * p.w, p.h * (4 * (k / 12 - 0.5) ** 2), 0]), p.d, p.d, 5),
  gable(o, p) {
    const [x, z, h] = [p.w / 2, p.d / 2, p.h];
    const l = Math.hypot(x, h);
    for (const s of [-1, 1]) {
      o.grid(cuts(l), cuts(p.d), (i, j) => [s * x * (1 - i), h * i, (j * 2 - 1) * z, (s * h) / l, x / l, 0, j * p.d, i * l]);
      o.grid(cuts(p.w), 1, (i, j) => [(i * 2 - 1) * x, j * h * (1 - Math.abs(i * 2 - 1)), s * z, 0, 0, s, i * p.w, j * h]);
    }
  },
  tree(o, p, seed, leaf) {
    const [h, w] = [p.h, p.w];
    const bend = (y) => [(chance(seed, 1) - 0.5) * w * 0.25 * (y / h) ** 2, y, (chance(seed, 2) - 0.5) * w * 0.25 * (y / h) ** 2];
    sweep(o, [0, 0.12, 0.3, 0.5, 0.72].map((k) => bend(k * h)), Math.max(0.08, w * 0.09), Math.max(0.08, w * 0.09), 7, false, 0.6);
    const tips = [];
    for (let k = 0; k < 9; k++) {
      const [a, up] = [k * 2.4 + chance(seed, k) * 1.2, 0.36 + 0.36 * chance(seed, k, 1)];
      const from = bend(up * h);
      const r = w * (0.26 + 0.2 * chance(seed, k, 2));
      const to = [from[0] + Math.cos(a) * r, from[1] + h * (0.14 + 0.16 * chance(seed, k, 3)), from[2] + Math.sin(a) * r];
      const mid = [(from[0] + to[0]) / 2, (from[1] + to[1]) / 2 - h * 0.015, (from[2] + to[2]) / 2];
      sweep(o, [from, mid, to], w * 0.03, w * 0.03, 5, false, 0.7);
      tips.push(to, [(mid[0] + to[0]) / 2, (mid[1] + to[1]) / 2 + h * 0.05, (mid[2] + to[2]) / 2]);
    }
    if (!leaf) return; // bare
    o.of(leaf, seed);
    tips.push(bend(h * 0.86), bend(h * 0.74));
    leaves(o, tips, w * 0.24, h * 0.13, clamp(Math.round(30 + w * 6), 30, 70), clamp(w * 0.045, 0.07, 0.3), seed, bend(h * 0.66));
  },
  leafs: (o, p, seed) => leaves(o, [[0, p.h / 2, 0]], p.w / 2, p.h / 2, clamp(Math.round(p.w * p.h * 40), 30, 500), clamp(p.w * 0.07, 0.06, 0.25), seed, [0, p.h * 0.3, 0]),
  tuft(o, p, seed) {
    const n = clamp(Math.round(10 + p.w * 22), 10, 60);
    for (let k = 0; k < n; k++) {
      const [a, r, h] = [chance(seed, k) * TAU, Math.sqrt(chance(seed, k, 1)) * p.w * 0.5, p.h * (0.5 + 0.5 * chance(seed, k, 2))];
      const [x, z, lean] = [Math.cos(a) * r, Math.sin(a) * r, 0.35 * h * (chance(seed, k, 3) + 0.2)];
      const t = chance(seed, k, 4) * TAU;
      const [bx, bz] = [Math.cos(t) * 0.02 * (1 + p.h), Math.sin(t) * 0.02 * (1 + p.h)];
      const [mx, mz, ex, ez] = [x + Math.cos(a) * lean * 0.35, z + Math.sin(a) * lean * 0.35, x + Math.cos(a) * lean, z + Math.sin(a) * lean];
      const c = (px, py, pz, v) => o.corner(px, py, pz, Math.cos(a) * 0.4, 1, Math.sin(a) * 0.4, k, v, (v * v) * 0.7);
      c(x - bx, 0, z - bz, 0); c(x + bx, 0, z + bz, 0); c(mx + bx * 0.7, h * 0.6, mz + bz * 0.7, 0.6);
      c(x - bx, 0, z - bz, 0); c(mx + bx * 0.7, h * 0.6, mz + bz * 0.7, 0.6); c(mx - bx * 0.7, h * 0.6, mz - bz * 0.7, 0.6);
      c(mx - bx * 0.7, h * 0.6, mz - bz * 0.7, 0.6); c(mx + bx * 0.7, h * 0.6, mz + bz * 0.7, 0.6); c(ex, h, ez, 1);
    }
  },
  rock(o, p, seed) {
    const [n, m] = [14, 9];
    const at = (i, j) => {
      const [a, b] = [(i % n) * (TAU / n), (j / m - 0.5) * Math.PI];
      const v = [Math.cos(a) * Math.cos(b), Math.sin(b), Math.sin(a) * Math.cos(b)];
      const s = chance(seed, 9) * 9;
      const r = 0.8 + 0.2 * Math.sin(v[0] * 3.1 + s) * Math.cos(v[2] * 2.7 - s) + 0.13 * Math.sin(v[1] * 5.3 + v[0] * 4.1 + s * 2) + 0.06 * Math.sin(v[2] * 11 + v[0] * 9 + s);
      return [v[0] * r * p.w * 0.5, Math.max(-0.1, p.h * 0.42 + v[1] * r * p.h * 0.58), v[2] * r * p.d * 0.5];
    };
    for (let j = 0; j < m; j++) for (let i = 0; i < n; i++) for (const t of [[[i, j], [i + 1, j], [i + 1, j + 1]], [[i, j], [i + 1, j + 1], [i, j + 1]]]) {
      const [a, b, c] = t.map(([x, y]) => at(x, y));
      const [u, v] = [b.map((q, k) => q - a[k]), c.map((q, k) => q - a[k])];
      const nr = [v[1] * u[2] - v[2] * u[1], v[2] * u[0] - v[0] * u[2], v[0] * u[1] - v[1] * u[0]];
      if (Math.hypot(...nr) < 1e-6) continue;
      const out = nr[0] * (a[0] + b[0]) + nr[1] * (a[1] + b[1] - p.h * 0.8) + nr[2] * (a[2] + b[2]) < 0 ? -1 : 1;
      for (const q of [a, b, c]) o.corner(...q, nr[0] * out, nr[1] * out, nr[2] * out, q[0] + q[2], q[1]);
    }
  },
  crystal: (o, p) => lathe(o, p.w, p.d, [[0, 0], [0.75, 0], [1, p.h * 0.3], [0.8, p.h * 0.72], [0.02, p.h]], 6, true),
  disc: (o, p) => lathe(o, p.w, p.d, [[0, 0], [1, 0], [1, p.h], [0, p.h]], clamp(Math.round(20 + p.w * 3), 20, 64)),
  bell: (o, p) => lathe(o, p.w, p.d, [[0.97, 0], [1, p.h * 0.02], [0.86, p.h * 0.18], [0.72, p.h * 0.45], [0.62, p.h * 0.7], [0.44, p.h * 0.87], [0.2, p.h * 0.96], [0, p.h]], clamp(Math.round(16 + p.w * 5), 16, 40)),
  bottle: (o, p) => lathe(o, p.w, p.d, [[0, 0], [0.9, 0], [1, p.h * 0.04], [1, p.h * 0.52], [0.86, p.h * 0.62], [0.42, p.h * 0.74], [0.34, p.h * 0.8], [0.34, p.h * 0.95], [0.44, p.h * 0.96], [0.44, p.h], [0, p.h]], clamp(Math.round(16 + p.w * 5), 16, 40)),
  cup: (o, p) => lathe(o, p.w, p.d, [[0, 0], [0.55, 0], [0.8, p.h * 0.2], [0.94, p.h * 0.55], [1, p.h], [0.93, p.h], [0.86, p.h * 0.55], [0.7, p.h * 0.24], [0, p.h * 0.14]], clamp(Math.round(16 + p.w * 5), 16, 48)),
  drop: (o, p) => lathe(o, p.w, p.d, Array.from({ length: 15 }, (_, k) => {
    const u = k / 14;
    return [Math.max(0, Math.sin(u * Math.PI) * (1 - u) ** 0.62 * 1.42), p.h * (1 - Math.cos(u * Math.PI * 0.5) ** 1.5)];
  }), clamp(Math.round(16 + p.w * 5), 16, 40)),
  figure(o, p, seed) { // somebody in a long coat: folds at the hem, shoulders, a bowed head
    const bow = 0.15 + 0.25 * chance(seed, 3);
    const outline = [[0.9, 0], [0.96, 0.02], [0.8, 0.2], [0.66, 0.4], [0.56, 0.56], [0.62, 0.68], [0.8, 0.775], [0.74, 0.815], [0.4, 0.85], [0.21, 0.868], [0.22, 0.885], [0.31, 0.915], [0.33, 0.945], [0.27, 0.98], [0.12, 1], [0, 1.002]];
    const at = (i, r, y) => {
      const a = i * TAU;
      const wide = r * p.w * 0.5 * (y < 0.55 ? 1 + 0.09 * (1 - y / 0.55) * Math.sin(a * 7 + chance(seed, 4) * 6) : 1);
      return [Math.cos(a) * wide, y * p.h, Math.sin(a) * wide * (y < 0.86 ? 0.62 : 0.92) + Math.max(0, y - 0.8) * bow * p.h]; // a head is round, a coat is not
    };
    for (let k = 0; k + 1 < outline.length; k++) {
      const [[r0, y0], [r1, y1]] = [outline[k], outline[k + 1]];
      o.grid(28, 1, (i, j) => {
        const [r, y] = [r0 + (r1 - r0) * j, y0 + (y1 - y0) * j];
        const [a, b, c, d] = [at(i, r, y), at(i + 0.01, Math.max(r, 0.05), y), at(i - 0.01, Math.max(r, 0.05), y), [at(i, r0, y0), at(i, r1, y1)]];
        const [u, v] = [b.map((x, n) => x - c[n]), d[1].map((x, n) => x - d[0][n])];
        return [...a, v[1] * u[2] - v[2] * u[1], v[2] * u[0] - v[0] * u[2], v[0] * u[1] - v[1] * u[0], i * p.w * 3, a[1], y < 0.4 ? 0.3 * (0.4 - y) : 0];
      });
    }
  },
  wheel(o, p) { // upright, with spokes and a hub
    const n = clamp(Math.round(20 + p.w * 3), 24, 56);
    const thick = clamp(p.w * 0.07, 0.03, 0.8);
    sweep(o, Array.from({ length: n }, (_, k) => [Math.cos((k / n) * TAU) * (p.w - thick) * 0.5, p.h / 2 + Math.sin((k / n) * TAU) * (p.h - thick) * 0.5, 0]), thick, p.d, 4, true);
    const m = clamp(Math.round(5 + p.w), 6, 12);
    for (let k = 0; k < m; k++) {
      const a = (k / m) * TAU;
      sweep(o, [[0, p.h / 2, 0], [Math.cos(a) * p.w * 0.47, p.h / 2 + Math.sin(a) * p.h * 0.47, 0]], thick * 0.6, Math.min(p.d, thick) * 0.7, 4);
    }
    sweep(o, [[0, p.h / 2, -p.d * 0.6], [0, p.h / 2, p.d * 0.6]], p.w * 0.14, p.w * 0.14, 12);
  },
  tube: (o, p) => sweep(o, Array.from({ length: cuts(p.w) + 1 }, (_, k, n = cuts(p.w)) => [(k / n - 0.5) * p.w, p.h / 2, 0]), p.h, p.d, 12),
};

/** Leaves as small bent cards around some points; their light comes from the whole crown, not from each card. */
function leaves(o, tips, rx, ry, each, size, seed, heart) {
  tips.forEach((tip, t) => {
    for (let k = 0; k < each; k++) {
      const [a, c, r] = [chance(seed, t, k) * TAU, chance(seed, t + 90, k) * 2 - 1, Math.cbrt(chance(seed, t + 180, k))];
      const s = Math.sqrt(1 - c * c);
      const p = [tip[0] + Math.cos(a) * s * r * rx, tip[1] + c * r * ry, tip[2] + Math.sin(a) * s * r * rx];
      const n = [p[0] - heart[0], (p[1] - heart[1]) * 1.2 + rx * 0.2, p[2] - heart[2]];
      const [b, g] = [chance(seed, t + 270, k) * TAU, chance(seed, t + 360, k) * TAU];
      const u = [Math.cos(b) * size, Math.sin(g) * size * 0.6, Math.sin(b) * size];
      const v = [-Math.sin(b) * size * 0.55 * Math.cos(g), size * 0.8, Math.cos(b) * size * 0.55 * Math.cos(g)];
      const q = (i, j) => o.corner(p[0] + u[0] * i + v[0] * j, p[1] + u[1] * i + v[1] * j, p[2] + u[2] * i + v[2] * j, ...n, k, j, 0.5);
      q(-1, 0); q(0, -0.8); q(1, 0);
      q(-1, 0); q(1, 0); q(0, 0.8);
    }
  });
}

const spare = new Float64Array(12);
/** Runs `make` with the part moved by x y z of its own space. */
function shifted(o, x, y, z, make) {
  const m = o.at;
  spare.set(m);
  spare[9] = m[9] + m[0] * x + m[1] * y + m[2] * z;
  spare[10] = m[10] + m[3] * x + m[4] * y + m[5] * z;
  spare[11] = m[11] + m[6] * x + m[7] * y + m[8] * z;
  o.at = spare;
  make();
  o.at = m;
}

/** Puts a form into a mesh. `item`: {parts, x, y, z, yaw, size, seed}; `matters`: name -> matter. */
export function build(out, item, matters) {
  item.parts.forEach((part, k) => {
    const m = matters[part.matter];
    if (!m || !BUILD[part.kind]) return;
    out.at = placed(part, item);
    out.of(m, item.seed + k * 7);
    BUILD[part.kind](out, part, item.seed + k * 7, part.leaf ? matters[part.leaf] : null);
  });
}

/** What a form is for light and for looks that must not be blocked: boxes {m: turn and place, h: half sizes, c: middle}, coarse but honest. */
export function boxes(item, matters) {
  const out = [];
  for (const part of item.parts) {
    const m = matters[part.matter];
    if (!m) continue;
    const at = placed(part, item);
    const add = (x, y, z, w, h, d, thin = 1) => {
      const k = item.size ?? 1;
      out.push({ part, m, thin, x: at[9] + at[0] * x + at[1] * y + at[2] * z, y: at[10] + at[3] * x + at[4] * y + at[5] * z, z: at[11] + at[6] * x + at[7] * y + at[8] * z,
        ax: [at[0] / k, at[3] / k, at[6] / k], ay: [at[1] / k, at[4] / k, at[7] / k], az: [at[2] / k, at[5] / k, at[8] / k], hx: (w / 2) * k, hy: (h / 2) * k, hz: (d / 2) * k });
    };
    const { kind, w, h, d } = part;
    const bar = Math.max(0.12, Math.min(w, h) * 0.11);
    if (kind === 'arch') {
      add(-w / 2, h * 0.35, 0, bar, h * 0.7, d);
      add(w / 2, h * 0.35, 0, bar, h * 0.7, d);
      add(0, h - bar, 0, w * 0.7, bar * 2, d);
    } else if (kind === 'ring' || kind === 'wheel') {
      const t = Math.min(d, w * 0.2);
      for (const [x, y, a, b] of [[0, t / 2, w * 0.6, t], [0, h - t / 2, w * 0.6, t], [-w / 2, h / 2, t, h * 0.6], [w / 2, h / 2, t, h * 0.6]]) add(x, y, 0, a, b, d);
    } else if (kind === 'tree') {
      add(0, h * 0.3, 0, w * 0.09, h * 0.6, w * 0.09);
      if (part.leaf) add(0, h * 0.68, 0, w * 0.8, h * 0.5, w * 0.8, 0.45);
    } else if (kind === 'tuft') continue;
    else if (kind === 'leafs') add(0, h / 2, 0, w * 0.8, h * 0.8, w * 0.8, 0.5);
    else if (kind === 'rope') add(0, h * 0.3, 0, w, d, d);
    else if (kind === 'cone' || kind === 'gable') add(0, h * 0.35, 0, w * 0.7, h * 0.7, kind === 'cone' ? d * 0.7 : d);
    else if (/ball|dome|rock|crystal|bell|bottle|cup|drop|figure/.test(kind)) add(0, h * (kind === 'dome' ? 0.4 : 0.5), 0, w * 0.82, h * 0.82, d * 0.82);
    else if (kind === 'stair') { add(0, h * 0.25, d * 0.0, w, h * 0.5, d); add(0, h * 0.6, -d * 0.3, w, h * 0.5, d * 0.4); } else add(0, h / 2, 0, w, h, kind === 'sheet' ? 0.06 : d);
  }
  return out;
}

/** How far along a look from o in direction v (as long as one likes) a box is met, or Infinity. */
export function meets(b, ox, oy, oz, vx, vy, vz) {
  const [px, py, pz] = [ox - b.x, oy - b.y, oz - b.z];
  let [near, far] = [0, Infinity];
  for (const [a, h] of [[b.ax, b.hx], [b.ay, b.hy], [b.az, b.hz]]) {
    const o = px * a[0] + py * a[1] + pz * a[2];
    const v = vx * a[0] + vy * a[1] + vz * a[2];
    if (Math.abs(v) < 1e-9) {
      if (Math.abs(o) > h) return Infinity;
      continue;
    }
    const [t0, t1] = v > 0 ? [(-h - o) / v, (h - o) / v] : [(h - o) / v, (-h - o) / v];
    if (t0 > near) near = t0;
    if (t1 < far) far = t1;
    if (near > far) return Infinity;
  }
  return near;
}
