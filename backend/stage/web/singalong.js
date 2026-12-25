// The moment near the end of a song in which she wants the one who watches to sing: she comes to the front, calls, holds the microphone out to him, puts a
// hand to her ear, and is delighted. What happens when has been worked out by the server (sing_along.py), on the beats of the song:
//   {from, till, words, turns: [{n, t, end}], steps: [{t, do: front|call|out|ear|joy|back}], calls: [{n, t, end, text}]}
// Here is where all of it is, for the way (way.js); how she plays it is in singer.js. The take stays one take: the camera comes to rest before her, the lines
// of the moment stand one after the other above her, and what she calls stands beside her. This file knows no page and no graphics card.
const clamp = (v, a, b) => (v < a ? a : v > b ? b : v);
const lerp = (a, b, t) => a + (b - a) * t;
const smooth = (t) => (t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t));
const turned = (a) => a - 2 * Math.PI * Math.round(a / (2 * Math.PI));

// ---------------------------------------------------------------- where it is

const R = 0.8; // m, her radius
const LARGE = 0.168; // her radius in m a metre away from the camera
const DEEP = 7.4; // m from the camera to the line
const EYE = 1.6; // m: the camera comes down to her
const IDLE = 0.045; // of its usual way the camera makes while it is with her
const [BEFORE, AFTER] = [1.5, 4.2]; // s that a link of the take keeps away from it: the camera is on its way through that so long
const [SOFT, EARLY] = [1.6, 2.6]; // s in which the camera comes to rest; s before it is sung a line of the moment stands there
const LEAST = 9; // s that a scene lasts

/** From when to when the camera is with her: from the line that is sung when she comes. */
function span(way, { from, till }) {
  const [before, last] = [undefined, ...way.lines.filter((l) => l.t < from)].slice(-2);
  const read = last ? way.time(last).read : 0;
  return [read > from ? Math.max(last.t - 0.4, before ? Math.min(way.time(before).read, last.t) : 0) : Math.max(from - 1.5, Math.min(from - 0.4, read + 0.1)), till]; // a line is never left in its middle; in a rest the camera turns to her in good time
}

/** What a Way knows of the moment before it is laid; null when there is none. */
export const invited = (way, moment) => (moment ? { ...moment, hold: span(way, moment) } : null);
const near = (along, t) => t > along.hold[0] - BEFORE && t < along.hold[1] + AFTER;

/** A link that would come while she is with him comes before it or after it. Gives the time at which scene k begins then. */
export function aside(way, k) {
  const { along, scenes, lines, duration } = way;
  const s = scenes[k];
  if (!along || !near(along, s.t)) return s.t;
  const [least, most] = [scenes[k - 1].t + LEAST, (scenes[k + 1]?.t ?? duration) - LEAST];
  const rest = (i) => Math.min(2, lines[i].t - (lines[i - 1] ? way.time(lines[i - 1]).read : -9));
  let best = null;
  lines.forEach((l, i) => {
    if (l.t < least || l.t > most || near(along, l.t - 1) || near(along, l.t + 1.6)) return;
    const cost = Math.abs(l.t - s.t) - 2 * rest(i);
    if (!best || cost < best.cost) best = { cost, t: l.t };
  });
  return best?.t ?? s.t;
}
/** Whether a scene may not begin with a line that is sung then. */
export const barred = (way, t) => !!way.along && near(way.along, t);

/** Once the scenes are settled: the one in which it is, or null when a link comes between. What the camera is in already stays as it was laid. */
export function settled(way, kept, old) {
  const { along, scenes } = way;
  if (kept && old?.along && old.along.k < kept) return old.along;
  if (!along) return null;
  const [a, b] = along.hold;
  const s = scenes.findLast((q) => q.t <= a);
  return s && s.k >= kept && (!s.k || s.t <= a - BEFORE + 0.3) && (s.k === scenes.length - 1 || s.end >= b + AFTER - 0.8) ? { ...along, k: s.k } : null;
}

const here = (way, s) => (way.along?.k === s.k ? way.along : null);
/** Whether a line is sung while the camera is with her. */
export const within = (way, s, l) => !!here(way, s) && l.t >= way.along.hold[0] && l.t < way.along.hold[1];

/** How quick the camera is, of its usual speed: it comes to rest before her, and goes on. */
export function pace(way, s, t) {
  const along = here(way, s);
  return along ? 1 - (1 - IDLE) * smooth((t - along.hold[0] + SOFT) / SOFT) * smooth((along.hold[1] + SOFT - t) / SOFT) : 1;
}
/** For how many seconds of a scene it goes nowhere. */
export const idle = (way, s) => (here(way, s) ? (1 - IDLE) * (way.along.hold[1] - way.along.hold[0] + SOFT) : 0);

/** It comes down, or up, to where one looks into her face. `raw`: the camera's places, still with corners. */
export function level(way, s, raw, rate) {
  const along = here(way, s);
  if (!along) return;
  const [a, b] = along.hold;
  const [from, till] = [Math.max(s.t + 0.2, a - 2.8), Math.min(s.end - 1.2, b + 2.8)];
  for (let i = 0; i < raw.length / 3; i++) {
    const t = s.t + i / rate;
    const k = smooth((t - from) / (a - from)) * smooth((till - t) / (till - b));
    if (k) raw[i * 3 + 1] = lerp(raw[i * 3 + 1], EYE, k);
  }
}

/** The room of the moment, as a director of photography would set it: the line above, she below it before the camera, and beside her what she calls. Given in parts
 *  of the picture, so that it is the same for the open and for the folded phone. `blocks(eye, point)`: whether something great stands between. */
export function room(way, s, blocks) {
  const along = here(way, s);
  if (!along) return;
  const { tx, ty } = way.lens;
  const tall = tx < ty;
  const ends = along.hold.map((t) => way.read(s, 'at', t));
  const far = Math.max(R / LARGE, R * (Math.max(3.4, 1 / (0.6 * Math.min(tx, ty))) + 1.2), (R * 3.3) / tx);
  const ahead = way.ahead(s, along.hold[0] - 0.5);
  const lay = (a) => {
    const [c, n] = [Math.cos(a), Math.sin(a)];
    const eye = ends.reduce((p, q) => ((q[0] - p[0]) * c + (q[2] - p[2]) * n > 0 ? q : p)); // where the camera is nearest to her: it may still be going backwards
    const tilt = Math.atan(0.92 * ty) - Math.atan(eye[1] / far); // so high it looks that she stands on the lower edge of the picture
    const height = (y, d) => eye[1] + d * Math.tan(tilt + Math.atan(y * ty)); // of a point that is seen so high in the picture
    const at = (x, d) => [eye[0] + c * d - n * x * tx * d, eye[2] + n * d + c * x * tx * d];
    const hers = at(tall ? 0 : -Math.min(0.26, Math.max(0, 0.9 - 3.3 * R / (far * tx))), far);
    const line = at(0, DEEP);
    const call = at(tall ? 0.3 : 0.56, far - 0.3); // on the side of the microphone: with the other hand she waves
    return {
      along: true, a, look: [eye[0] + c * far, eye[1] + far * Math.tan(tilt), eye[2] + n * far], facing: Math.atan2(eye[2] - line[1], eye[0] - line[0]), hers: [hers[0], 0, hers[1]],
      line: { x: line[0], z: line[1], y0: height(tall ? 0.36 : 0.29, DEEP), y1: height(0.92, DEEP), w: 1.86 * tx * DEEP * Math.cos(tilt) },
      call: { x: call[0], z: call[1], y0: height(tall ? 0.0 : -0.42, far - 0.3), y1: height(tall ? 0.3 : 0.02, far - 0.3), w: (tall ? 1.25 : 0.72) * tx * far, facing: Math.atan2(eye[2] - call[1], eye[0] - call[0]) },
    };
  };
  let best = null;
  for (const off of [0, 0.18, -0.18, 0.36, -0.36, 0.58, -0.58, 0.85, -0.85, 1.2, -1.2, 1.6, -1.6, 2.1, -2.1]) {
    const it = lay(ahead + off);
    const [x, , z] = it.hers;
    const r = [-Math.sin(it.a), Math.cos(it.a)];
    let score = -0.9 * Math.abs(off) - (way.stopped(s, x, z, R) ? 6 : 0) - (s.small && Math.hypot(x - s.middle[0], z - s.middle[1]) > s.round - R ? 9 : 0);
    if (s.sunny) score -= 1.6 * smooth(1 - Math.abs(turned(it.a - s.sunAt)) / 0.75);
    for (const e of ends) {
      for (const u of [-0.48, -0.24, 0, 0.24, 0.48]) for (const v of [0.1, 0.5, 0.9]) if (blocks(e, [it.line.x + r[0] * it.line.w * u, lerp(it.line.y0, it.line.y1, v), it.line.z + r[1] * it.line.w * u])) score -= 0.6;
      for (const u of [-1.4, 0, 1.4]) for (const y of [0.3, 1, 1.9]) if (blocks(e, [x + r[0] * R * u, y * R * 1.2, z + r[1] * R * u])) score -= 0.8;
      if (blocks(e, [it.call.x, (it.call.y0 + it.call.y1) / 2, it.call.z])) score -= 1;
    }
    if (!best || score > best.score) best = { score, ...it };
  }
  if (best.score < -5) return void (way.along = null); // there is no place for the two of them
  Object.assign(along, { place: best });
  along.boards = along.calls.map((c) => { // what she calls stands there from the beat on, and is gone before anything else is called
    const { x, z, y0, y1, w, facing } = best.call;
    const next = along.calls.find((o) => o.t > c.t)?.t ?? Infinity;
    const [h, t1] = [y1 - y0, Math.min(Math.max(c.end + 0.5, c.t + 1.15), next - 0.25, along.till + 0.4)];
    return { n: c.n, verse: c.n, call: true, on: 'hang', x, z, y0, w, h, em: h, facing, fit: 1, curve: 0, t0: c.t, t1, read: t1, shown: c.t - 0.02, till: t1 + 0.1, whole: { w, h, y0 }, stones: [] };
  });
}

/** The board of a line of the moment, as Way.scout gives one; `block`: how large its words get in a room. */
export function board(way, lines, block) {
  const { place } = way.along;
  const { x, z, y0, y1, w } = place.line;
  const high = (y1 - y0) / lines.length;
  const parts = lines.map((l) => block(l, w, high));
  const h = parts.reduce((a, p) => a + p[1], 0);
  const { t0 } = way.time(lines[0]);
  const { t1, read: sung } = way.time(lines.at(-1));
  const read = way.lines.some((l) => l.t > lines.at(-1).t && l.t < way.along.hold[1]) ? sung : way.along.hold[1]; // the camera is with her until then, whatever is read
  return { along: true, n: lines[0].n, verse: lines[0].n, t0, t1, read, score: 9, on: 'hang', x, z, y0: lerp(y0, y1 - h, 0.55), w: Math.max(...parts.map((p) => p[0])), h, large: 1, parts, facing: place.facing, look: place.look, side: 1, d: DEEP, curve: 0, stones: [] };
}

/** When its lines may be seen: each as early as he needs it to be ready, but never two at once. What he is to sing stands there as soon as she calls for it, and
 *  what only others call in between, in brackets, gives way to that. */
export function shows(way, all) {
  const { along } = way;
  if (!along?.place || !all.some((v) => v.along)) return;
  const hers = all.filter((v) => v.along);
  const aside = (v) => /^\s*\([^)]*\)\s*$/.test(way.lines.find((l) => l.n === v.n).text);
  const asked = new Set(along.turns.map((o) => o.n));
  for (const v of all) if (!v.along && v.t1 < along.till) for (const b of v.mates) b.till = Math.min(b.till, Math.max(v.read + 0.2, along.hold[0] + 0.3)); // what stands behind her from before would only be in the way
  hers.forEach((v, i) => {
    const asks = asked.has(v.n);
    const step = asks && along.steps.findLast((o) => o.t < v.t0 && /call|ear/.test(o.do));
    const before = all.slice(0, all.indexOf(v)).filter((o) => !(step && aside(o) && o.read > step.t)).at(-1);
    const shown = Math.min(v.t0 - (aside(v) ? 0 : 0.12), Math.max(v.t0 - EARLY, (before?.read ?? -9) + 0.1, step ? step.t : -9));
    for (const b of v.mates) Object.assign(b, { asks, shown, till: along.till + 0.6 });
    for (const o of hers.slice(0, i)) for (const b of o.mates) b.till = Math.min(b.till, shown + 0.05);
  });
}

/** Where the camera looks at a moment of it, from `eye`; null at any other time. */
export function gaze(way, s, t, eye) {
  const along = here(way, s);
  if (!along?.place || t < along.hold[0] || t > along.hold[1]) return null;
  const d = along.place.look.map((v, c) => v - eye[c]);
  const l = Math.hypot(...d);
  return d.map((v) => v / l);
}

/** Before a line that is sung after it the camera does not turn away from her sooner than this. */
export const leaves = (way, s, t) => (here(way, s)?.place && t >= way.along.hold[1] ? way.along.hold[1] : -Infinity);

/** She comes from wherever she is to the front, on the beat, and stays there. `forward(t)`: a place ahead on the way. */
export function comes(way, s, spots, put, forward) {
  const along = here(way, s);
  if (!along?.place) return;
  const [a, b] = along.hold;
  const { hers, a: angle } = along.place;
  for (let k = spots.length - 1; k > 0; k--) if (spots[k].t > a - 0.9 && spots[k].t < b) spots.splice(k, 1);
  const back = [Math.cos(angle) * 1.7 - Math.sin(angle) * 1.5 * s.side, Math.sin(angle) * 1.7 + Math.cos(angle) * 1.5 * s.side];
  if (along.from - a > 1) put(a - 0.4, hers[0] + back[0], 0, hers[2] + back[1]); // she is in the picture while the line before it is sung
  put(along.from + 0.5, ...hers); // a leap begins half a second before its place
  if (!spots.some((p) => p.t >= b && p.t < b + 1.2)) put(b + 0.4, ...forward(b + 0.6));
  spots.sort((p, q) => p.t - q.t);
}

/** Nothing is drawn in or out while the camera is with her. `z`: how far the lens is drawn in, by moments. */
export function still(way, z, rate) {
  if (way.along?.place) z.fill(1, Math.max(0, Math.floor((way.along.hold[0] - 0.4) * rate)), Math.min(z.length, Math.ceil((way.along.hold[1] + 0.4) * rate)));
}

/** What the things of the place must not hide: she, whole, and what she calls. */
export function sights(way, s) {
  const along = here(way, s);
  if (!along?.place) return [];
  const { hers: [x, , z], call } = along.place;
  const eyes = [0, 0.5, 1].map((u) => way.read(s, 'at', lerp(along.hold[0], along.hold[1], u)));
  return [{ eyes, aims: [0.4, 1.3, 2.3].flatMap((k) => [-1.2, 0, 1.2].map((u) => [x - Math.sin(along.place.a) * R * u, R * k, z + Math.cos(along.place.a) * R * u])), x, z, far: 16 },
    { eyes, aims: [[call.x, (call.y0 + call.y1) / 2, call.z]], x: call.x, z: call.z, far: 16 }];
}

/** Her calls as lines, for whoever lights up letters when they are heard: syllable by syllable. */
export const spoken = (along) => (along?.calls ?? []).map((c) => {
  const letters = [...c.text.replace(/\s/g, '')];
  return { n: c.n, t: c.t, end: c.end, text: c.text, chars: letters.map((_, i) => c.t + ((c.end - c.t) * 0.7 * i) / letters.length) };
});
