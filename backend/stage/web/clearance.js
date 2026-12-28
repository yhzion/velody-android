const { abs, cos, exp, hypot, max, min, sin, sqrt } = Math;
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const offset = (a, b, k = 1) => a.map((x, i) => x + k * b[i]);
const scale = (a, k) => a.map((x) => x * k);
const unit = (a) => scale(a, 1 / (hypot(...a) || 1));
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const ZERO = [0, 0, 0];
const RAYS = [[0, -1, 0], [0, 0, 1], [0, 0, -1]];
const TURNS = [-0.72, 0, 0.72];

export class Clearance {
  constructor(weights) {
    this.weights = [[0, 0], ...weights.map(([a, b]) => [1 - a - b, b])];
    this.hold = this.weights.at(-1);
    this.round = new Float64Array(4);
    this.reset();
    this.face = new Float64Array(4);
  }

  reset() {
    this.time = null;
    this.arms = [null, null];
  }

  project(body, m, x, y, size, time) {
    if (this.time == null || time < this.time || time - this.time > 0.25 || cos(body.view - this.view) < 0.95) this.reset();
    this.time = time;
    this.view = body.view;
    this.size = size;
    this.x = x + (m[0] * body.x + m[2] * body.y) * body.near;
    this.y = y + (m[1] * body.x + m[3] * body.y) * body.near;
    this.mat = m;
    this.near = body.near;
    this.shape = body.shape;
    body.matrices(m, this.round, this.face);
    const [a, b, c, d] = this.round;
    const det = a * d - b * c;
    this.round.set([d / det, -b / det, -c / det, a / det]);
  }

  depth(x, y, z, r) {
    if (abs(z) >= 60 + r) return 0;
    const [a, b, c, d] = this.round, s = this.shape;
    x -= this.x;
    y -= this.y;
    const u = a * x + c * y, v = b * x + d * y;
    let q = u, p = v;
    for (let i = 0; i < 3; i++) {
      const h = p / 60, h4 = h ** 4, t = 0.5 - 0.5 * h / sqrt(sqrt(sqrt(1 + h4 * h4))), g = 1 - t;
      const e = g ** 3, f = 3 * g * g * t, j = 3 * g * t * t, k = t ** 3;
      q = (u - s[0] * e - s[1] * f - s[2] * j - s[3] * k) / (s[4] * e + s[5] * f + s[6] * j + s[7] * k);
      p = v - (s[8] * g + s[9] * t) * q;
    }
    return p > 2 ? 0 : max(0, 60 + r - sqrt(q * q + p * p + z * z)) * min(1, (2 - p) / 6);
  }

  arm(body, i, shoulder, elbow, wrist, palm, first, hand, part, dt) {
    const { strokes, count } = body, { size, weights, hold } = this;
    const previous = this.arms[i];
    const from = first + 3;
    const score = (e, w, steps, hit, cutoff = Infinity) => {
      let largest = 0;
      for (let j = from; j < count; j++) {
        const k = j * 8;
        const [a, b] = j < hand ? weights[j - first] : hold;
        const [c, d] = j < hand ? weights[j - first + 1] : hold;
        const x0 = strokes[k] + size * (a * e[0] + b * w[0]), x1 = strokes[k + 4] + size * (c * e[0] + d * w[0]);
        const y0 = strokes[k + 1] + size * (a * e[1] + b * w[1]), y1 = strokes[k + 5] + size * (c * e[1] + d * w[1]);
        const z0 = strokes[k + 2] / size + a * e[2] + b * w[2], z1 = strokes[k + 6] / size + c * e[2] + d * w[2];
        const r0 = strokes[k + 3] / size, r1 = strokes[k + 7] / size;
        for (let n = 0; n <= steps; n++) {
          const f = n / steps, g = 1 - f;
          const x = x0 * g + x1 * f, y = y0 * g + y1 * f, z = z0 * g + z1 * f;
          const depth = this.depth(x, y, z, r0 * g + r1 * f);
          if (depth <= largest) continue;
          largest = depth;
          if (hit) { hit[0] = (x - this.x) / size; hit[1] = (y - this.y) / size; hit[2] = z; }
          if (largest >= cutoff) return largest;
        }
      }
      return largest;
    };
    const hit = [0, 0, 0];
    const native = score(ZERO, ZERO, 3, hit);
    if (native < 1.5 && !previous) return;
    if (native < 1.5 && palm.z < -24) { this.arms[i] = null; return; }
    if (hit[2] < -32 && native < 12 && palm.z < -28 && !previous) return;

    const [a, b, c, d] = this.mat, near = this.near / size, inv = 1 / (near * (a * d - b * c));
    const local = ([x, y, z]) => [(d * x - c * y) * inv, (a * y - b * x) * inv, z];
    const screen = ([x, y, z]) => [(a * x + c * y) * near, (b * x + d * y) * near, z];
    const joint = (p) => local([(p.x - shoulder.x) / size, (p.y - shoulder.y) / size, p.z - shoulder.z]);
    const E = joint(elbow), W = joint(wrist), upper = hypot(...E), fore = hypot(...offset(W, E, -1));
    if (min(upper, fore) < 2) { this.arms[i] = null; return; }
    const oldW = previous?.w ?? ZERO, oldE = previous?.e ?? ZERO;
    const outward = unit([(shoulder.x - this.x) / size, -28, 0]);
    const away = min(1, hypot(...hit) / 32);
    const raw = unit(offset(scale(hit, away), outward, 26 * (1 - away)));
    const ray = previous ? unit(offset(previous.ray, offset(raw, previous.ray, -1), 1 - exp(-24 * dt))) : raw;
    const history = offset(E, local(oldE));
    let best = null, bound = Infinity;
    const trial = (dir, travel, poleOnly = false) => {
      const delta = offset(scale(dir, travel), oldW, -1), jump = hypot(...delta);
      const wanted = offset(W, local(offset(oldW, delta, min(1, (12 + 1300 * dt) / (jump || 1)))));
      const h = unit(wanted);
      if (!dot(h, h)) return;
      const distance = max(abs(upper - fore) + 0.001, min(upper + fore - 0.001, hypot(...wanted)));
      const along = (upper ** 2 - fore ** 2 + distance ** 2) / (2 * distance);
      const radial = sqrt(max(0, upper ** 2 - along ** 2));
      let bend = unit(offset(history, h, -dot(history, h)));
      if (hypot(...bend) < 0.01) bend = unit(cross(h, abs(h[1]) < 0.9 ? RAYS[0] : [1, 0, 0]));
      const side = cross(h, bend), w = screen(offset(scale(h, distance), W, -1));
      for (const angle of poleOnly ? [0] : TURNS) {
        const next = offset(scale(h, along), offset(scale(bend, cos(angle)), side, sin(angle)), radial);
        const e = screen(offset(next, E, -1));
        if (wrist.z <= -28 && wrist.z + w[2] > -12 && hit[2] <= -15) continue;
        const effort = 0.16 * (hypot(...e) + hypot(...w)) + 0.8 * (hypot(...offset(w, oldW, -1)) + hypot(...offset(e, oldE, -1)));
        const crossing = hit[2] < -24 ? max(0, wrist.z + w[2] + 10) : hit[2] > 24 ? max(0, 10 - wrist.z - w[2]) : 0;
        const cost = effort + 3 * crossing;
        if (cost >= bound) continue;
        const value = cost + 6 * score(e, w, 2, null, (bound - cost) / 6);
        if (value < bound) { bound = value; best = { e, w, ray }; }
      }
    };
    if (native < 1.5) trial(oldW, exp(-18 * dt), true);
    else {
      trial(oldW, 1, true);
      trial(ZERO, 0);
      const directions = [ray, outward, RAYS[0]];
      if (hit[2] > -24) directions.push(RAYS[1]);
      if (hit[2] < 4) directions.push(RAYS[2]);
      for (const dir of directions) for (const distance of [18, 36, 56, 80]) trial(dir, distance);
    }
    if (!best || hypot(...best.e) + hypot(...best.w) < 0.2 || score(best.e, best.w, 5) > max(1.5, score(ZERO, ZERO, 5)) + 0.01) {
      this.arms[i] = null;
      return;
    }
    this.arms[i] = best;
    const { e, w } = best;
    for (let j = first; j < count; j++) for (let end = 0; end < 2; end++) {
      const k = 8 * j + 4 * end, [a, b] = j < hand ? weights[j - first + end] : hold;
      strokes[k] += size * (a * e[0] + b * w[0]);
      strokes[k + 1] += size * (a * e[1] + b * w[1]);
      strokes[k + 2] += size * (a * e[2] + b * w[2]);
      body.cover(strokes[k], strokes[k + 1], strokes[k + 3]);
    }
    elbow.x += size * e[0]; elbow.y += size * e[1]; elbow.z += e[2];
    wrist.x += size * w[0]; wrist.y += size * w[1]; wrist.z += w[2];
    palm.x += size * w[0]; palm.y += size * w[1]; palm.z += w[2];
    shoulder.a = elbow.a = Math.atan2(elbow.y - shoulder.y, elbow.x - shoulder.x);
    wrist.a = Math.atan2(wrist.y - elbow.y, wrist.x - elbow.x);
    const end = body.parts;
    for (let j = part; j < end; j++) {
      const k = j * 8, from = body.part[k + 6];
      body.count = body.part[k + 7];
      body.parts = j;
      if (from === hand) body.together(from, palm.x, palm.y, palm.x, palm.y, 0.6);
      else {
        const a = 8 * from, b = 8 * body.count - 4;
        body.together(from, strokes[a], strokes[a + 1], strokes[b], strokes[b + 1], 1);
      }
    }
    body.count = count;
    body.parts = end;
  }
}
