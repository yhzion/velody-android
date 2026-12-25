// A path is laid once, before the camera follows it. All times here are rows of the padded [x, floor, z, radius, leap] table.
import { boxes, meets } from './forms.js';

const smooth = (t) => t < 0 ? 0 : t > 1 ? 1 : t * t * (3 - 2 * t);
const legs = 0.35;
const span = (b, x, z) => Math.abs(b.ax[0] * x + b.ax[2] * z) * b.hx + Math.abs(b.ay[0] * x + b.ay[2] * z) * b.hy + Math.abs(b.az[0] * x + b.az[2] * z) * b.hz;

function obstacle(stone, end) {
  const { ax, ay, az, hx, hy, hz, x, y, z, from = 0, till = end } = stone;
  const high = Math.abs(ax[1]) * hx + Math.abs(ay[1]) * hy + Math.abs(az[1]) * hz;
  return { stone, x, z, bottom: y - high, top: y + high, dx: span(stone, 1, 0), dz: span(stone, 0, 1), from: Math.max(0, Math.ceil(from)), to: Math.min(end, Math.floor(till)) };
}

// Sweep against the local axes, not the world-aligned envelope. An arch is three separate solids, never a wall.
function crosses(b, x, y, z, dx, dy, dz, r, half) {
  let enter = 0, leave = 1;
  for (let k = 0; k < 3; k++) {
    const a = k === 0 ? b.ax : k === 1 ? b.ay : b.az;
    const h = (k === 0 ? b.hx : k === 1 ? b.hy : b.hz) + r + half * Math.abs(a[1]);
    const p = x * a[0] + y * a[1] + z * a[2];
    const v = dx * a[0] + dy * a[1] + dz * a[2];
    if (Math.abs(v) < 1e-10) {
      if (Math.abs(p) >= h) return false;
    } else {
      const edge = v > 0 ? h : -h;
      enter = Math.max(enter, (-edge - p) / v);
      leave = Math.min(leave, (edge - p) / v);
      if (enter > leave) return false;
    }
  }
  return true;
}

function hits(p, i, b) {
  const a = i * 5, c = i === b.to ? a : a + 5;
  const r = Math.max(p[a + 3], p[c + 3]);
  const y = p[a + 1] + p[a + 4], next = p[c + 1] + p[c + 4];
  if (Math.min(y, next) >= b.top - 1e-7 || Math.max(y, next) + 3 * r <= b.bottom) return false;
  const x = p[a] - b.x, z = p[a + 2] - b.z, dx = p[c] - p[a], dz = p[c + 2] - p[a + 2];
  if (Math.abs(x) > b.dx + r + Math.abs(dx) || Math.abs(z) > b.dz + r + Math.abs(dz)) return false;
  const foot = y - b.stone.y;
  return crosses(b.stone, x, foot + 2 * p[a + 3], z, dx, next - y + 2 * (p[c + 3] - p[a + 3]), dz, r, 0)
    || crosses(b.stone, x, foot + 0.72 * r, z, dx, next - y, dz, legs * r, (0.72 - legs) * r);
}

function contacts(p, objects) {
  const out = [];
  for (const b of objects) {
    let last;
    for (let i = b.from; i <= b.to; i++) if (hits(p, i, b)) {
      if (!last || last.to < i) {
        last = { from: i, to: i, b };
        out.push(last);
      }
      last.to = Math.min(i + 1, b.to);
    }
  }
  return out.sort((a, b) => a.from - b.from);
}

// A short crossing gets a single arc, not a step up followed by a second hop on the far edge.
function jump(p, group, rate, end) {
  const { from, to } = group;
  if (to - from > rate * 0.96 || from < 1 || to >= end) return null;
  const x = p[5 * to] - p[5 * from], z = p[5 * to + 2] - p[5 * from + 2], travel = Math.hypot(x, z);
  const r = p[5 * from + 3];
  if (travel < r * 0.5) return null;
  let high = 0, first = Infinity, last = -Infinity;
  for (const hit of group.hits) {
    const half = span(hit.b.stone, x / travel, z / travel);
    const centre = (hit.b.x * x + hit.b.z * z) / travel;
    first = Math.min(first, centre - half);
    last = Math.max(last, centre + half);
    if (last - first > 2.5 * r) return null;
    for (let i = hit.from; i <= hit.to; i++) high = Math.max(high, (hit.b.top - p[i * 5 + 1]) / p[i * 5 + 3]);
  }
  if (high > 1.000001) return null;
  const middle = (from + to) / 2;
  const clear = (to - from) / (2 * Math.sqrt(1 - (high + 0.21) / 1.56));
  const half = Math.ceil(Math.max(rate * (0.29 + 0.12 * high), (to - from) * 0.5 + rate * 0.22, clear));
  const a = Math.floor(middle - half), b = Math.ceil(middle + half);
  if (a < 0 || b > end || b - a > 1.55 * rate) return null;
  const arc = (i) => {
    const u = (i - a) / (b - a);
    return 4 * u * (1 - u) * smooth(Math.min(u, 1 - u) / 0.12);
  };
  const peak = Math.max(0.53, (high + 0.21) / arc(from));
  if (peak > 1.6) return null;
  for (let i = a; i <= b; i++) if (p[i * 5 + 4] > 0.01 * r) return null;
  return { a, b, peak, arc };
}

function turns(p, group, rate, end) {
  const { from, to } = group;
  const x = p[to * 5] - p[from * 5], z = p[to * 5 + 2] - p[from * 5 + 2];
  const length = Math.hypot(x, z);
  const result = [];
  // Try both sides of the whole group, never pick a side afresh at each frame.
  const tryAxis = (ux, uz) => {
    for (const sign of [1, -1]) {
      const nx = ux * sign, nz = uz * sign;
      let shift = 0, r = Infinity;
      for (const hit of group.hits) {
        const { b } = hit, edge = span(b.stone, nx, nz);
        for (let i = hit.from; i <= hit.to; i++) {
          const j = i * 5;
          const width = b.top < p[j + 1] + p[j + 3] ? legs : 1;
          shift = Math.max(shift, edge + (width + 0.22) * p[j + 3] - (p[j] - b.x) * nx - (p[j + 2] - b.z) * nz);
          r = Math.min(r, p[j + 3]);
        }
      }
      if (!r || shift > 4 * r) continue;
      const ramp = Math.ceil(rate * Math.max(0.68, 0.66 * shift / r));
      const hold = Math.ceil(rate * 0.18);
      const a = Math.max(0, from - hold - ramp), b = Math.min(end, to + hold + ramp);
      const first = Math.max(0, from - hold), last = Math.min(end, to + hold);
      if ((first - a < ramp && first !== 0) || (b - last < ramp && last !== end)) continue;
      const weight = (i) => i < first ? smooth((i - a) / ramp) : i > last ? smooth((b - i) / ramp) : 1;
      result.push({ a, b, dx: nx * shift, dz: nz * shift, weight, cost: shift * (1 + (length ? Math.abs(nx * x + nz * z) / length : 0)) });
    }
  };
  if (length > 1e-6) tryAxis(-z / length, x / length);
  const { az } = group.hits[0].b.stone;
  tryAxis(az[0], az[2]);
  tryAxis(-az[2], az[0]);
  return result.sort((a, b) => a.cost - b.cost);
}

/** Plan on the worker, not in the render loop. from/till and returned from/to are inclusive row numbers, including padding. */
export function around(she, stones, { rate, only = null }) {
  if (!stones.length || !she.length) return [];
  const end = she.length / 5 - 1;
  const objects = stones.map((stone) => obstacle(stone, end));
  const hitsOnWay = contacts(she, objects);
  if (!hitsOnWay.length) return [];
  const groups = [];
  for (const hit of hitsOnWay) {
    const prev = groups.at(-1);
    if (prev && hit.from <= prev.to + rate * 1.35) {
      prev.to = Math.max(prev.to, hit.to);
      prev.hits.push(hit);
    } else groups.push({ from: hit.from, to: hit.to, hits: [hit] });
  }
  const path = she.slice(), events = [];
  let settled = -1;
  for (const group of groups) {
    const { from, to } = group;
    const usable = (step) => {
      const { a, b } = step;
      if (a < settled) return false;
      for (let i = a; i <= b; i++) {
        const j = i * 5;
        if (step.arc) path[j + 4] = Math.max(she[j + 4], step.peak * step.arc(i) * she[j + 3]);
        else {
          const u = step.weight(i);
          path[j] = she[j] + u * step.dx;
          path[j + 2] = she[j + 2] + u * step.dz;
          if (i > a && Math.hypot(path[j] - path[j - 5] - (she[j] - she[j - 5]), path[j + 2] - path[j - 3] - (she[j + 2] - she[j - 3])) * rate > 3 * she[j + 3]) return false;
        }
      }
      for (const q of objects) for (let i = Math.max(q.from, a - 1); i <= Math.min(q.to, b); i++) {
        if (hits(path, i, q) && (i >= from && i <= to || !hits(she, i, q))) return false;
      }
      return true;
    };
    let step = jump(she, group, rate, end);
    if (!step || !usable(step)) {
      if (step) path.set(she.subarray(step.a * 5, (step.b + 1) * 5), step.a * 5);
      step = only === 'over' ? null : turns(she, group, rate, end).find((turn) => {
        if (usable(turn)) return true;
        path.set(she.subarray(turn.a * 5, (turn.b + 1) * 5), turn.a * 5);
        return false;
      });
    }
    if (step) {
      she.set(path.subarray(step.a * 5, (step.b + 1) * 5), step.a * 5);
      settled = step.b;
    }
    for (const hit of group.hits) events.push({ from: step?.a ?? hit.from, to: step?.b ?? hit.to, how: step ? step.arc ? 'over' : 'round' : 'stuck', stone: hit.b.stone });
  }
  return events;
}

function blocksCamera(at, stone, first = 0, last = at.length / 3 - 1) {
  const b = { ...stone, hx: stone.hx + .32, hy: stone.hy + .32, hz: stone.hz + .32 };
  for (let i = first * 3; i < last * 3; i += 3) {
    if (Math.abs(at[i] - b.x) > b.hx + b.hy + b.hz + Math.abs(at[i + 3] - at[i])) continue;
    if (meets(b, at[i], at[i + 1], at[i + 2], at[i + 3] - at[i], at[i + 4] - at[i + 1], at[i + 5] - at[i + 2]) <= 1) return true;
  }
  return false;
}

// A prop explicitly called for in the way belongs to one run between marks. Do this before placing the words.
export function crossing(way, s) {
  s.crossing = null;
  const set = s.set.find((q) => q.how === 'cross' && !q.moves);
  const form = set && s.own.forms[set.form];
  if (!form || s.marks.length < 2 || form.high * set.size < .13) return;
  const { rate } = way, { she, at, pad } = s;
  const call = way.along?.k === s.k && way.along.hold;
  for (let k = 1; k < s.marks.length; k++) {
    const t = (s.marks[k - 1].till + s.marks[k].from) / 2;
    if (t < s.t + (s.k ? 6 : 2) || t > Math.min(s.end - 6, way.duration - 2) || (call && t > call[0] - 4 && t < call[1] + 4)) continue;
    const mid = pad + Math.round((t - s.t) * rate), j = mid * 5;
    const dx = she[j + 5] - she[j - 5], dz = she[j + 7] - she[j - 3];
    const speed = Math.hypot(dx, dz) * rate / 2, r = she[j + 3];
    if (speed < 1.2 || form.r * set.size > 2 * r || form.high * set.size > 5 * r) continue;
    if (she[j + 4] > .01 || Math.abs(she[j + 1]) > .01) continue;
    const angle = Math.atan2(dz, dx), side = form.high * set.size > r ? -s.side * 0.65 * r : 0;
    const item = { crossing: true, name: set.form, parts: form.parts, x: she[j] - side * Math.sin(angle), y: she[j + 1], z: she[j + 2] + side * Math.cos(angle),
      yaw: -angle - Math.PI / 2, size: set.size, seed: way.seed, when: t };
    const stones = boxes(item, s.own.matters);
    if (!stones.length || way.stopped(s, item.x, item.z, form.r * item.size)) continue;
    if (stones.some((stone) => blocksCamera(at, stone))) continue;
    const trial = she.slice();
    const events = around(trial, stones, { rate });
    const e = events[0];
    if (!e || e.how === 'stuck' || events.some((o) => o.from !== e.from || o.to !== e.to)) continue;
    if (trial.subarray(e.from * 5, (e.to + 1) * 5).some((v, i) => i % 5 === 3 && Math.abs(v - r) > .001)) continue;
    const from = s.t + (e.from - pad) / rate, till = s.t + (e.to - pad) / rate;
    if (from < s.marks[k - 1].till - .55 || till > s.marks[k].from + .55) continue;
    she.set(trial.subarray(e.from * 5, (e.to + 1) * 5), e.from * 5);
    s.crossing = { item, kind: e.how, from: from - .22, till: till + .26 };
    return;
  }
}

function inFrame(way, s, trial, a, b) {
  for (let i = a; i <= b; i++) {
    const j = i * 5;
    const cam = way.at(s.t + (i - s.pad) / way.rate, s);
    const [, y, d] = way.seen(cam, [trial[j], trial[j + 1] + trial[j + 4] + 4.3 * trial[j + 3], trial[j + 2]]);
    if (d <= 0 || y > d * way.lens.ty * .96) return false;
  }
  return true;
}

// Only vertical motion is allowed once the words stand. A painted stripe is not a hurdle.
export function steps(way, s, items) {
  const { rate } = way, { she, pad } = s;
  const from = pad + Math.ceil((s.k ? 5.5 : .5) * rate);
  const till = pad + Math.floor((Math.min(s.end - (s.leave ? 5 : 0), way.duration) - s.t) * rate);
  if (till <= from) return [];
  const solids = [], drop = new Set();
  const start = s.encore && pad + Math.floor((s.encore.from - s.t) * rate);
  const end = s.encore && pad + Math.ceil((s.encore.till - s.t) * rate);
  for (const it of items) {
    if (it.back || it.name === s.thing || it.name === s.from?.thing) continue;
    for (const stone of boxes(it, s.own.matters)) {
      const high = Math.abs(stone.ax[1]) * stone.hx + Math.abs(stone.ay[1]) * stone.hy + Math.abs(stone.az[1]) * stone.hz;
      if (stone.y + high < 0.13 || stone.thin < .45) continue;
      stone.from = from;
      stone.till = till;
      solids.push(stone);
      stone.owner = it;
      if (s.encore && it.name !== s.hero?.name && it.name !== 'host' && !it.crossing && blocksCamera(s.at, stone, start, end)) drop.add(it);
    }
  }
  if (!solids.length) return [];
  const trial = she.slice(), jumps = [];
  const call = way.along?.k === s.k && way.along.hold;
  for (const e of around(trial, solids, { rate, only: 'over' })) {
    const a = s.t + (e.from - pad) / rate, b = s.t + (e.to - pad) / rate;
    const item = e.stone.owner;
    const unsafe = e.how === 'stuck' || e.from <= from || e.to >= till || item.moves || item.name === 'host' || drop.has(item) || (call && a < call[1] + 1.7 && b > call[0] - 1.7)
      || (s.encore && a < s.encore.till + .3 && b > s.encore.from - .3)
      || (s.crossing && a < s.crossing.till + .3 && b > s.crossing.from - .3)
      || s.boards.some((board) => b > (board.shown ?? board.t0) - .4 && a < board.read + .4)
      || !inFrame(way, s, trial, e.from, e.to);
    if (unsafe) {
      if (item.name !== s.hero?.name && !item.crossing) drop.add(item);
      continue;
    }
    if (jumps.at(-1)?.start === e.from) continue;
    const heights = new Float64Array(e.to - e.from + 1);
    for (let i = e.from; i <= e.to; i++) heights[i - e.from] = trial[i * 5 + 4];
    jumps.push({ kind: 'over', from: a - .22, till: b + .26, start: e.from, heights });
  }
  if (drop.size) for (let i = items.length - 1; i >= 0; i--) if (drop.has(items[i])) items.splice(i, 1);
  return jumps;
}

export function land(s, jumps) {
  s.jumps = jumps;
  for (const { start, heights } of jumps) for (let k = 0; k < heights.length; k++) s.she[(start + k) * 5 + 4] = heights[k];
}
