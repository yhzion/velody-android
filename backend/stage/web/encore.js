// One accent per held shot. Heights are baked into the actor and camera paths before playing.
import { pose } from './body.js';
import { meets } from './forms.js';

const smooth = (x) => x <= 0 ? 0 : x >= 1 ? 1 : x * x * (3 - 2 * x);
const gap = (u, a, b) => smooth((u - a) / (b - a));
const peak = (u, a, b, c, d) => gap(u, a, b) * (1 - gap(u, c, d));
const lengths = { pixel: 5.4, flight: 7.2, fall: 6.6, reef: 7.4 };

function moments(way, s) {
  const stop = Math.min(way.duration, s.end);
  const target = s.t + (stop - s.t) * (s.accent ?? 0.5);
  const call = way.along?.k === s.k && way.along.hold;
  const options = [];
  const assigned = s.shots.some((q) => q.stunt);
  for (let i = 0; i < s.shots.length; i++) {
    const shot = s.shots[i];
    if (assigned && !shot.stunt) continue;
    const mark = s.marks?.[i] ?? shot;
    const kind = shot.stunt ?? s.stunt;
    if (!Object.hasOwn(lengths, kind)) continue;
    const from = Math.max(shot.from, mark.from, s.t + (s.k ? 5 : 0.6));
    const till = Math.min(shot.till, mark.till, stop - (s.leave ? 5 : 0.5));
    if (call && from < call[1] + 1.6 && till > call[0] - 1.6) continue;
    if (s.crossing && from < s.crossing.till + 0.3 && till > s.crossing.from - 0.3) continue;
    const offer = (a, b, sung) => {
      const length = Math.min(lengths[kind], b - a);
      if (length < (kind === 'pixel' ? 3 : 3.6)) return;
      const start = Math.min(b - length, Math.max(a, target - length * 0.5));
      const score = length - 0.36 * Math.abs(start + length * 0.5 - target);
      options.push({ kind, from: start, till: start + length, sung, score });
    };
    let a = from;
    for (const board of s.boards) {
      const shown = board.shown ?? board.t0;
      if (shown > till + 0.4) break;
      offer(a, Math.min(shown - 0.4, till), false);
      a = Math.max(a, board.read + 0.4);
    }
    offer(a, till, false);
    if (kind === 'reef') offer(from, till, true);
  }
  return options.sort((a, b) => a.sung - b.sung || b.score - a.score);
}

// Hold at the crest, then fall with constant acceleration. The final quarter of the descent is the catch.
function descent(u) {
  if (u <= 0) return 1;
  if (u >= 1) return 0;
  return u < 0.75 ? 1 - u * u / 0.75 : (1 - u) ** 2 / 0.25;
}

function lift(kind, u) {
  if (kind === 'pixel') return peak(u, 0.61, 0.76, 0.77, 0.94);
  if (kind === 'fall') return gap(u, 0, 0.39) * descent((u - 0.49) / 0.43);
  if (kind === 'reef') return peak(u, 0, 0.26, 0.7, 1) * (0.81 + 0.19 * Math.sin(3 * Math.PI * u));
  return peak(u, 0, 0.35, 0.64, 1) * (0.91 + 0.09 * Math.sin(Math.PI * u));
}

// The crane rises behind her, tips over the rim and waits a fraction of a second before following the plunge.
function crane(kind, u) {
  if (kind === 'pixel') return 0;
  if (kind === 'fall') return gap(u, 0, 0.43) * descent((u - 0.535) / 0.465);
  return lift(kind, u) * (kind === 'flight' ? 0.91 : 0.76);
}

const pitch = (kind, u) => kind === 'fall' ? 0.16 * peak(u, 0.18, 0.52, 0.76, 1) : 0;

export function stageFlight(way, s, rate) {
  s.encore = null;
  if (!s.shots?.length || (!s.stunt && !s.shots.some((q) => q.stunt))) return;
  const options = moments(way, s);
  if (!options.length) return;
  const stones = [...s.solid, ...s.boards.flatMap((b) => b.stones)];
  for (const cue of options) {
    fly(way, s, rate, cue, stones);
    if (s.encore) break;
  }
}

// Reject a shot without touching the tables, so another mark in this scene can take the same cue.
function fly(way, s, rate, cue, stones) {
  const { kind, from, till, sung } = cue;
  const start = s.pad + Math.ceil((from - s.t) * rate) + 1;
  const last = s.pad + Math.floor((till - s.t) * rate) - 1;
  const { she, at, looks, ups } = s;
  if (start < 1 || last + 1 >= Math.min(she.length / 5, at.length / 3)) return;
  const duration = (last - start) / rate, radius = she[start * 5 + 3];
  const rise = { pixel: 1.45 * radius, flight: Math.min(8, duration * 1.42), fall: Math.min(9, duration * 1.42), reef: 3 * radius }[kind];
  let height = sung ? radius * 0.45 : rise;
  const margin = (r) => stones.map((q) => ({ ...q, hx: q.hx + r, hy: q.hy + r, hz: q.hz + r }));
  const heads = margin(radius * 1.3), eyes = margin(0.32);
  const cam = { eye: [0, 0, 0], look: [0, 0, 0], up: [0, 0, 0] };
  const rail = way.lens.ty * 0.96;
  let follow = 1;
  for (let i = start; i <= last; i++) {
    const j = i * 5, k = i * 3;
    if (Math.abs(she[j + 3] - radius) > radius * 0.005 || she[j + 4] > 0.01) return;
    const u = (i - start) / (last - start);
    const up = lift(kind, u), eye = sung ? 0 : crane(kind, u);
    if (!up && !eye) continue;
    const y = she[j + 1] + 2 * radius;
    if (up) for (const b of heads) height = Math.min(height, meets(b, she[j], y, she[j + 2], 0, up, 0));
    if (eye) for (const b of eyes) height = Math.min(height, meets(b, at[k], at[k + 1], at[k + 2], 0, Math.max(up, eye), 0));
    way.at(s.t + (i - s.pad) / rate, s, cam);
    const [, v, d] = way.seen(cam, [she[j], y, she[j + 2]]);
    if (d < 3 * radius) return;
    const angle = pitch(kind, u), c = Math.cos(angle), b = Math.sin(angle);
    const vertical = cam.up[1] * c + cam.look[1] * b, depth = cam.look[1] * c - cam.up[1] * b;
    if (vertical <= rail * Math.abs(depth)) return;
    const high = (rail * (d * c - v * b) - (v * c + d * b)) / (vertical - rail * depth) - 2.3 * radius;
    const low = (rail * (d * c - v * b) + (v * c + d * b)) / (vertical + rail * depth) - 2 * radius;
    if (kind === 'pixel' || sung) height = Math.min(height, high / up);
    else if (up > eye) follow = Math.min(follow, high / ((up - eye) * rise));
    else if (eye > up) follow = Math.min(follow, low / ((eye - up) * rise));
  }
  if (height < radius * (kind === 'pixel' ? 0.9 : kind === 'reef' ? 0.25 : 5)) return;
  follow = Math.max(0, follow);
  // Check the sight line, too: a ledge between her and the camera can hide her even if both paths are clear.
  for (let i = start; stones.length && i <= last; i++) {
    const j = i * 5, k = i * 3, u = (i - start) / (last - start);
    const h = lift(kind, u), eye = sung ? 0 : crane(kind, u);
    const y = at[k + 1] + (sung || kind === 'pixel' ? 0 : height * (h + (eye - h) * follow));
    for (const b of stones) if (meets(b, at[k], y, at[k + 2], she[j] - at[k], she[j + 1] + height * h + 2 * radius - y, she[j + 2] - at[k + 2]) < 1) return;
  }
  for (let i = start + 1; i < last; i++) {
    const k = i * 3, u = (i - start) / (last - start), h = lift(kind, u);
    const eye = sung ? 0 : crane(kind, u);
    she[i * 5 + 4] += height * h;
    if (sung || kind === 'pixel') continue;
    at[k + 1] += height * (h + (eye - h) * follow);
    if (kind === 'fall') {
      const a = pitch(kind, u);
      const c = Math.cos(a), b = Math.sin(a);
      for (let j = k; j < k + 3; j++) {
        const l = looks[j], v = ups[j];
        looks[j] = l * c - v * b;
        ups[j] = v * c + l * b;
      }
    }
  }
  s.encore = { kind, from: s.t + (start - s.pad) / rate, till: s.t + (last - s.pad) / rate, height, sung, side: s.side ?? 1, seed: ((way.seed + s.k * 17) % 113) / 113 };
}

export function facing(cue, t, yaw) {
  if (!cue || t <= cue.from || t >= cue.till || cue.kind === 'fall' || cue.kind === 'over' || cue.kind === 'round') return yaw;
  const u = (t - cue.from) / (cue.till - cue.from);
  const turn = cue.kind === 'pixel' ? 0.16 : cue.kind === 'reef' ? 0.46 * Math.cos(2 * Math.PI * u) : 0.82;
  return yaw + (cue.side * turn - yaw) * peak(u, 0, 0.26, 0.72, 1);
}

const spread = pose({ handL: [-0.96, -0.11, 0.22], handR: [0.92, -0.33, 0.1], footL: [-0.28, 0.32, -0.26], footR: [0.34, 0.14, -0.44], side: -0.15, lean: 0.28, head: [0, -0.2, 0] });
const sweep = pose({ handL: [-0.86, -0.47, 0.05], handR: [0.97, 0.02, 0.12], footR: [0.19, 0.4, -0.22], footL: [-0.24, 0.1, -0.31], side: 0.18, lean: 0.34 });
const dive = pose({ handL: [-0.42, -0.84, 0], handR: [0.5, -0.78, 0.23], footL: [-0.2, 0.06, 0.32], footR: [0.39, 0.25, 0.25], lean: 0.27, head: [0, 0.4, 0] });
const coil = pose({ hips: [0, 17, 0], handL: [-0.6, 0.68, -0.3], handR: [0.68, 0.68, -0.38], lean: 0.21 });
const spring = pose({ handL: [-0.78, -0.33, 0.21], handR: [0.4, -0.83, 0.28], footL: [-0.38, 0.2, 0.17], footR: [0.15, 0.6, 0.32], side: 0.23 });
const vault = pose({ handL: [-0.72, -0.52, 0.4], handR: [0.93, 0.13, -0.27], footL: [-0.24, 0.7, 0.42], footR: [0.32, 0.43, -0.41], lean: 0.23, side: -0.09 });
const skirt = pose({ handL: [-0.8, 0.3, 0.12], handR: [0.65, 0.19, 0.47], twist: 0.18, side: 0.16, lean: 0.15 });

/** Layer a gesture over the score, leaving her independent finger tracks, springs and learned poses intact. */
export function performStunt(cue, t, goal) {
  if (!cue || t <= cue.from || t >= cue.till) return;
  const u = (t - cue.from) / (cue.till - cue.from);
  let a = spread, b = sweep, mix = gap(u, 0.22, 0.8), strength = peak(u, 0, 0.27, 0.74, 1) * 0.91;
  if (cue.kind === 'over') {
    a = coil;
    b = vault;
    mix = peak(u, 0.16, 0.39, 0.6, 0.81);
    strength = peak(u, 0, 0.15, 0.82, 1) * 0.94;
  } else if (cue.kind === 'round') {
    a = b = skirt;
    strength = peak(u, 0, 0.4, 0.54, 1) * 0.4;
  } else if (cue.kind === 'reef') {
    mix = 0.5 - 0.5 * Math.cos(u * Math.PI * 4);
    strength *= 0.7;
  } else if (cue.kind === 'fall') {
    b = dive;
    mix = peak(u, 0.44, 0.62, 0.77, 0.92);
    strength = peak(u, 0.15, 0.37, 0.88, 1);
  } else if (cue.kind === 'pixel') {
    if (u < 0.45) {
      a = spring;
      b = sweep;
      mix = peak(u, 0.18, 0.25, 0.29, 0.39);
      strength = peak(u, 0.05, 0.15, 0.32, 0.45) * 0.8;
    } else {
      a = coil;
      b = spring;
      mix = peak(u, 0.6, 0.69, 0.82, 0.93);
      strength = peak(u, 0.48, 0.59, 0.91, 1);
    }
  }
  for (let i = 0; i < goal.length; i++) goal[i] += (a[i] + (b[i] - a[i]) * mix - goal[i]) * strength;
}
