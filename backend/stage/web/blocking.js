// Her part of the take, as a director blocks a scene: where she stands, when she leaves for the next mark, and how the camera follows. It is settled from the
// phrases of the song before anything else is set; the great things, the words and the small things are put where they leave this way free. She has one size in
// a scene, and the lens one width: how large she is in the picture is only how near the camera has come. Only a link into a smaller or larger world changes
// her size, by as much as the camera's distance changes, so that in the picture she stays as she is.
// This file knows no page and no graphics card.
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));

export const R = 0.42; // m, her radius: with legs and headdress she is as high as a grown-up
export const [WIDE, TALL] = [2.8, 4.3]; // in radii, including fingertips, sway and headdress above the extended legs
const STEP = 0.25; // m from point to point of a scene's line
const RUN = 3.6; // m/s: she is no quicker between two marks
const GO = 2.6; // s from one mark to the next
const LEAVES = { into: 3.6, onto: 3.6, tilt: 3.4, under: 3 }; // s before such a link she is on her way to it
const LEAST = 58; // css px across her body: smaller, her fingers can not be read

/** How near the camera is to her when it has come as near as it does, and how far away it is at most. */
export function reach(way) {
  const { tx, ty } = way.lens;
  const near = Math.max(R / (0.24 * tx), R / (0.19 * ty));
  return { near, far: Math.max(near * 1.25, Math.min(near * 1.75, (R * way.screen.h) / ty / LEAST)) };
}

/** How far the thing of a link reaches from the middle of its opening, or of its upper side, towards the one who comes. */
const front = (kind, hole, top, room) => (/into|out/.test(kind) ? Math.max(0, hole.d - 0.4 - 1.2 * hole.w) : Math.max(top.r, (room ?? 0) * 0.9));


/** When she holds a mark and when she goes on: [{from, till}]. She leaves with a phrase, where the voice rests longest near the time that a shot should last. */
export function shots(way, s) {
  const link = way.scenes[s.k + 1] && s.link;
  const shut = Math.min(s.end, way.duration + 5) - (LEAVES[link] ?? 0);
  const want = lerp(9.5, 6.5, s.energy);
  const call = way.along?.k === s.k ? way.along.hold : null;
  const verses = way.verses(s);
  const starts = verses.map((v, i) => ({ t: v[0].t, rest: Math.min(2.5, v[0].t - (i ? way.time(verses[i - 1].at(-1)).read : s.t)) }));
  const bars = way.beats?.downbeats?.map((k) => ({ t: way.beats.beats[k], rest: -0.6 })) ?? [];
  const moves = [];
  let t = s.t;
  if (s.retreat) { // the camera withdraws, and she leaves the thing with it: marks() knows when exactly
    t = s.t + (s.retreat[0] + (s.retreat[1] - s.retreat[0]) * 0.6) / s.v;
    moves.push({ from: t - GO * 0.6, till: t + GO * 0.6 });
  }
  while (shut - t > want * 1.35) {
    const goal = t + want;
    const near = [...starts, ...bars, { t: goal, rest: -1 }].filter((c) => c.t > t + want * 0.6 && c.t < Math.min(t + want * 1.5, shut - want * 0.5));
    if (!near.length) break;
    const best = near.reduce((a, c) => (Math.abs(c.t - goal) - 1.2 * c.rest < Math.abs(a.t - goal) - 1.2 * a.rest ? c : a));
    moves.push({ from: best.t - GO * 0.55, till: best.t + GO * 0.45 });
    t = best.t;
  }
  const kept = call ? moves.filter((m, i) => (s.retreat && !i) || m.till < call[0] - 1.5 || m.from > call[1] + 3) : moves;
  if (call) kept.push({ from: call[1] + 0.2, till: call[1] + 0.2 + GO });
  kept.sort((a, b) => a.from - b.from);
  const out = [];
  let from = s.t;
  for (const m of kept) {
    if (s.retreat && !out.length) m.till = Math.min(m.till, shut - 0.6); // in however short a scene she has to come away from the thing
    else if (m.till > shut - 1 || m.from < from) continue;
    out.push({ from, till: m.from });
    from = m.till;
  }
  out.push({ from, till: Math.max(from, shut) });
  return out;
}

/** 0 while the camera is with her at a mark, 1 in the middle of the way to the next one: it goes after her, a little later than she. */
export function going(s, t) {
  let most = 0;
  for (let i = 1; i < s.shots.length; i++) {
    const [a, b] = [s.shots[i - 1].till + 0.3, s.shots[i].from + 0.9];
    most = Math.max(most, Math.sin(Math.PI * clamp((t - a) / (b - a), 0, 1)) ** 2);
  }
  return most;
}

/** The line over the ground on which both of them go, by metres from its beginning; it goes straight on at both ends. */
class Line {
  constructor(s) {
    this.points = s.points;
    this.step = s.long / (s.points.length - 1);
  }

  at(h, aside = 0) {
    const { points, step } = this;
    const k = clamp(Math.floor(h / step), 0, points.length - 2);
    const [p, q] = [points[k], points[k + 1]];
    const u = h / step - k;
    const [dx, dz] = [(q[0] - p[0]) / step, (q[1] - p[1]) / step];
    return [p[0] + dx * u * step - dz * aside, 0, p[1] + dz * u * step + dx * aside];
  }

  /** How far along it a point is, near `h`. */
  of(x, z, h) {
    let [best, least] = [h, Infinity];
    for (let g = h - 3; g <= h + 6; g += STEP / 2) {
      const [a, , b] = this.at(g);
      const d = (a - x) ** 2 + (b - z) ** 2;
      if (d < least) [best, least] = [g, d];
    }
    return best;
  }
}

/** Where her marks are: [{from, till, h0, h1}], in metres along the line. While she holds one the camera comes nearer; where it comes too far she walks on slowly. */
export function marks(way, s) {
  const line = new Line(s);
  const { near, far } = reach(way);
  const along = new Float64Array(s.n);
  for (let i = 0, h = 0; i < s.n; i++) along[i] = h = line.of(s.at[(i + s.pad) * 3], s.at[(i + s.pad) * 3 + 2], h);
  const moment = (t) => clamp(Math.round((t - s.t) * way.rate), 0, s.n - 1);
  const { leave } = s;
  const most = !leave || !LEAVES[leave.kind] ? Infinity : line.of(leave.at[0], leave.at[2], s.long + 3) - (leave.kind === 'under' ? 0 : leave.kind === 'tilt' ? 1.2 : 1.2 + front(leave.kind, s.hole, s.top, s.thingRoom)); // before the thing through which she leaves
  if (s.retreat && s.shots[1]) { // she goes over to the other lane while the camera swings round into it
    const [far0, spent] = s.retreat;
    const when = (h) => s.t + Math.max(0, along.findIndex((v) => v >= h)) / way.rate;
    const from = when(lerp(far0, spent, 0.3));
    const till = Math.max(when(lerp(far0, spent, 0.95)), from + GO);
    const rest = s.shots.slice(1).filter((q) => q.till > till + 1);
    s.shots = [{ from: s.shots[0].from, till: from }, ...(rest.length ? rest : [{ from: till, till: Math.max(till, s.shots.at(-1).till) }])];
    s.shots[1].from = Math.max(s.shots[1].from, till);
  }
  s.marks = s.shots.map((q, i) => {
    if (!i && s.retreat) { // before the thing out of which the camera has come
      const { link } = way.scenes[s.k - 1];
      const h = 0.9 + front(link, s.from.hole, s.from.top, s.from.room) + (link === 'lift' ? s.stand0.x : 0);
      return { ...q, h0: h, h1: h };
    }
    const [a, b] = [moment(q.from), moment(q.till)];
    const closest = Math.max(near * (s.hook && i === s.shots.length - 1 ? 0.9 : 1), Math.min(s.at[(a + s.pad) * 3 + 1], s.at[(b + s.pad) * 3 + 1]) * 1.7);
    const h1 = Math.min(most, along.slice(a, b + 1).reduce((v, h) => Math.max(v, h)) + closest);
    let h0 = along[a] + Math.max(far, closest);
    const goes = i === s.shots.length - 1 && /into|onto/.test(leave?.kind); // then she sets off as soon as it has come near: path() sees to that
    for (let j = goes ? b : a; j < b; j++) { // it never comes nearer in between
      const u = (j - a) / (b - a);
      h0 = Math.max(h0, (along[j] + closest * 0.7 - h1 * u) / (1 - u));
    }
    return { ...q, h0: Math.min(h1, h0), h1 };
  });
  for (let i = 1; i < s.marks.length; i++) { // a long way takes longer
    const [a, b] = [s.marks[i - 1], s.marks[i]];
    const more = (1.5 * Math.abs(b.h0 - a.h1)) / RUN - (b.from - a.till);
    if (more <= 0) continue;
    a.till = Math.max(lerp(a.from, a.till, 0.6), a.till - more / 2);
    b.from = Math.min(lerp(b.from, b.till, 0.4), b.from + more / 2);
  }
}

const mix = (p, q, u) => p.map((v, c) => lerp(v, q[c], u));

/** Her way through a scene, a row [x, y, z, r, leap] for every moment, still with corners. */
export function path(way, s) {
  const line = new Line(s);
  const { near } = reach(way);
  const out = (s.hers = new Float64Array(s.n * 5));
  const { marks: all, leave } = s;
  const [prev, next] = [way.scenes[s.k - 1], way.scenes[s.k + 1]];
  const base = (t) => {
    const i = Math.max(0, all.findLastIndex((m) => m.from <= t));
    const m = all[i];
    if (t <= m.till || !all[i + 1]) return line.at(lerp(m.h0, m.h1, clamp((t - m.from) / Math.max(0.1, m.till - m.from), 0, 1)));
    const u = smooth((t - m.till) / (all[i + 1].from - m.till));
    if (i || !s.retreat) return line.at(lerp(m.h1, all[i + 1].h0, u));
    const [p, q] = [line.at(m.h1), line.at(all[i + 1].h0)]; // aside first, and then along the other lane
    return [lerp(p[0], q[0], 1 - Math.cos((u * Math.PI) / 2)), 0, lerp(p[2], q[2], Math.sin((u * Math.PI) / 2))];
  };
  const eye = (i) => [0, 1, 2].map((c) => s.at[(i + s.pad) * 3 + c]);
  const apart = (i, p, r) => {
    const e = eye(i);
    return Math.hypot(e[0] - p[0], e[1] - p[1] - 2 * r, e[2] - p[2]);
  };
  const rows = [];
  for (let i = 0; i < s.n; i++) rows.push([...base(s.t + i / way.rate), R, 0]);
  const call = way.along?.k === s.k && way.along.place && way.along;
  if (call) { // she is with him: a little behind her place until the beat on which she comes to the front
    const [a, b] = call.hold;
    const back = [Math.cos(call.place.a) * R * 2, 0, Math.sin(call.place.a) * R * 2];
    rows.forEach((row, i) => {
      const t = s.t + i / way.rate;
      const k = smooth((t - a + 1.4) / 1.6) * smooth((b + 0.4 + GO - t) / GO);
      if (!k) return;
      const front = smooth((t - call.from + 0.5) / 0.8);
      const to = call.place.hers.map((v, c) => v + back[c] * (1 - front));
      for (let c = 0; c < 3; c++) row[c] = lerp(row[c], to[c], k);
    });
  }
  if (prev && /out|lift/.test(prev.leave.kind)) { // out of the small world: she comes after the camera and is as large as it is far away
    const { fit, kind } = prev.leave;
    const last = prev.marks.at(-1);
    const from = fit.back(new Line(prev).at(last.h1));
    const least = R / fit.s;
    const place = kind === 'out' ? 0 : s.stand0.x; // of the opening, or of the middle of what she stood on
    const rim = front(kind, s.from.hole, s.from.top, s.from.room);
    const soon = call && call.hold[0] - s.t < 5; // he is called as soon as the camera is out: she goes straight to her place
    const seen = Math.max(near / R, apart(0, from, least) / least); // she stays as large in the picture as she was when the link came
    let [r, gone, takes, old] = [least, -1, 1.3, null];
    for (let i = 0; i < s.n; i++) {
      const row = rows[i];
      const first = [place + rim + 0.25 + (0.9 * r) / R, 0, 0]; // the nearer, the smaller she is
      const t = i / way.rate;
      if (gone < 0 && (eye(i)[0] - first[0] > near * (kind === 'out' ? 0.25 : 0.5) || t > (soon ? 0.3 : kind === 'out' ? 2 : 9))) gone = t;
      const to = soon ? row : mix(first, row, smooth((r - R * 0.7) / (R * 0.3)));
      if (gone === t) takes = clamp((1.5 * Math.hypot(to[0] - from[0], to[2] - from[2])) / RUN, 1.3, soon ? 1.3 : 2.6); // s that the leap takes: a wide one is no quicker
      const u = gone < 0 ? 0 : smooth((t - gone) / takes);
      let p = mix(from, to, u);
      const far = u < 1 || !old ? 0 : Math.hypot(p[0] - old[0], p[2] - old[2]) * way.rate;
      if (far > RUN) p = mix(old, p, RUN / far); // her place may be a long way off
      old = p;
      r = clamp(Math.max(apart(i, p, r) / seen, R * (soon ? smooth(t / 2) : smooth((t - 1.5) / 4))), r, R);
      row.splice(0, 5, ...p, r, u && u < 1 ? Math.sin(Math.PI * u) * r : 0);
      if (r >= R && u >= 1 && far <= RUN) break;
    }
  }
  if (next && LEAVES[leave.kind]) {
    const { fit, kind } = leave;
    const to = fit.point(new Line(next).at(next.marks[0].h0));
    const f = [Math.cos(s.exit), 0, Math.sin(s.exit)];
    const last = all.at(-1);
    const free = call ? call.hold[1] : -Infinity; // while she calls him she goes nowhere
    let start = Math.max(last.till, free);
    if (/into|onto/.test(kind)) for (let t = Math.max(all.length > 1 ? all.at(-2).till + 0.6 : s.t + 1.5, s.end - 9, free); t < last.till; t += 0.1) { // the camera has come near: she goes on before it reaches her
      const i = Math.round((t - s.t) * way.rate);
      if (apart(i, rows[i], R) > near * 0.95) continue;
      start = t;
      break;
    }
    const fits = kind === 'into' ? s.hole.w * 0.19 : s.top.r * 0.5; // so small she can go through it, or stand on it
    const least = R * fit.s;
    const floor = fit.point([0, 0, 0])[1];
    const rim = kind === 'into' || kind === 'onto' ? front(kind, s.hole, s.top, s.thingRoom) : 0;
    const sung = way.verses(s).map((v) => [way.time(v[0]).t0, way.time(v.at(-1)).read - 0.3]);
    const waits = (t) => kind === 'onto' && t < s.end - 4.5 && sung.some(([a, b]) => t > a && t < b); // she leaps up between two verses, not before the words of one
    let [r, gone, large] = [R, -1, R];
    const begins = clamp(Math.round((start - s.t) * way.rate), 0, s.n - 1);
    const away = Math.max(0, Math.hypot(rows[begins][0] - leave.at[0], rows[begins][2] - leave.at[2]) - rim - 1);
    const takes = clamp((1.5 * away) / RUN, 1.2, Math.max(1.2, s.end - 2 - start)); // s to the thing through which she leaves
    const before = (i, r) => { // on her way to that thing, a little in front of it
      const door = leave.at.map((v, c) => (c === 1 ? 0 : v - f[c] * (rim + 0.25 + (0.9 * r) / R)));
      return mix(rows[i].slice(0, 3), door, smooth((s.t + i / way.rate - start) / takes));
    };
    // m from her to the camera at most, from a moment on until it passes her: it may come near her and fall back again, and she does not shrink for that
    const [ahead, soonest] = [new Float64Array(s.n + 1), Math.round(way.rate / 2)];
    if (/into|onto/.test(kind)) {
      let past = begins;
      for (let i = begins; i < s.n; i++) if ((ahead[i] = apart(i, before(i, R), R)) < ahead[past]) past = i;
      ahead.fill(0, past);
      for (let i = past - 1; i >= begins; i--) ahead[i] = Math.max(ahead[i], ahead[i + 1]);
    }
    for (let i = begins; i < s.n; i++) {
      const t = s.t + i / way.rate;
      const row = rows[i];
      const was = [row[0], row[1], row[2]];
      if (kind === 'under') {
        row.splice(0, 3, ...mix(was, to, smooth((t - start) / (s.end - 0.6 - start))));
        continue;
      }
      if (kind === 'tilt') { // to the foot of the wall, and up on it
        const foot = leave.at.map((v, c) => v - f[c] * R);
        const u = (t - start) / 1.5;
        row.splice(0, 3, ...(u < 1 ? mix(was, foot, smooth(u)) : mix(foot, to, smooth((t - start - 1.5) / (s.end - 0.3 - start - 1.5)))));
        continue;
      }
      const p = before(i, r);
      if (gone < 0 && t > start + takes - 0.8 && ((r <= Math.max(least * 1.2, fits) && !waits(t)) || t > s.end - 1.3)) gone = t;
      const u = gone < 0 ? 0 : smooth((t - gone) / Math.min(1.1, s.end - 0.1 - gone));
      const e = eye(i);
      p[1] = clamp(e[1] - 0.4 * Math.hypot(e[0] - p[0], e[2] - p[2]), 0, floor) * smooth(((t - start) / takes - 0.6) / 0.4); // once she is there she rises with the look of the camera, which comes to the height of the opening
      const at = mix(p, to, u);
      const lands = smooth((t - s.end + 1.9) / 1.2); // when the link comes she has the measure of what is there
      if (!lands) large = r;
      r = clamp(Math.min((R * Math.max(ahead[Math.min(i + soonest, s.n)], apart(i, at, r))) / near, lerp(large, least, lands)), least, Math.max(least, r));
      row.splice(0, 5, ...at, r, u && u < 1 ? Math.sin(Math.PI * u) * r * 1.5 : 0);
    }
  }
  rows.forEach((row, i) => out.set(row, i * 5));
}
