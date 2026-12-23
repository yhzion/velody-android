// How far her accents lie from the dancer's, in the time of the song: node tools/dance/landing.mjs <scene.json> <dancer.json>
// dancer.json: { t: [s], upperL: [[x, y, z]], foreL, upperR, foreR, shoulders } as the skeleton has them, x to the right, y down. An accent is where
// the arms come to rest after a fast way; hers is looked for within half a count of it, on the body that the page moves with its springs.
import fs from 'fs';
import { AT, Body, REST } from '../../backend/stage/web/body.js';
import { Dancer, Repertoire } from '../../backend/stage/web/dance.js';
const WEB = new URL('../../backend/stage/web/', import.meta.url);
const known = new Repertoire(async (u) => (fs.existsSync(new URL(u, WEB)) ? JSON.parse(fs.readFileSync(new URL(u, WEB))) : null));
await known.ready;
const [s, man] = process.argv.slice(2, 4).map((f) => JSON.parse(fs.readFileSync(f)));
/** Seen from the chest, so that a turn, which she makes in her own way, is no accent of the arms. `line` goes from shoulder to shoulder. */
const own = (v, line) => { const a = Math.atan2(line[2], line[0]), [c, z] = [Math.cos(a), Math.sin(a)]; return [v[0] * c + v[2] * z, v[1], v[2] * c - v[0] * z]; };
const BONES = ['upperL', 'foreL', 'upperR', 'foreR'];
const d = new Dancer(known), body = new Body(), under = REST.slice(), her = [];
d.learn(s, s.plan);
for (let t = Math.max(0, s.from - 2); t < s.from + s.seconds; t += 1 / 120) {
  d.at(t, under);
  body.aim(under, null);
  body.move(1 / 120);
  her.push([t, BONES.flatMap((b) => own(body.pose.subarray(AT[b], AT[b] + 3), body.pose.subarray(AT.shoulders, AT.shoulders + 3)))]);
}
const his = man.t.map((t, i) => [t, BONES.flatMap((b) => own(man[b][i], man.shoulders[i]))]);
const speed = (track) => track.map(([t, v], i) => { const [u, w] = track[Math.max(0, i - 1)]; return [t, i ? Math.hypot(...v.map((x, k) => x - w[k])) / (t - u) : 0]; });
const softly = (list, wide) => list.map(([t], i) => { let a = 0, n = 0; for (let k = i; k >= 0 && t - list[k][0] <= wide; k--) { a += list[k][1]; n++; } for (let k = i + 1; k < list.length && list[k][0] - t <= wide; k++) { a += list[k][1]; n++; } return [t, a / n]; });
/** Where a fast way ends: the moment at which it has slowed to a third of its peak. */
const accents = (track) => {
  const v = softly(speed(track), 0.034), top = [...v].map((x) => x[1]).sort((a, b) => a - b)[Math.floor(v.length * 0.9)], out = [];
  for (let i = 1; i < v.length - 1; i++) {
    if (v[i][1] < v[i - 1][1] || v[i][1] <= v[i + 1][1] || v[i][1] < top * 0.6) continue;
    const e = v.findIndex((x, k) => k > i && (x[1] < v[i][1] / 3 || (x[1] > v[i][1])));
    if (e > 0 && v[e][1] < v[i][1] / 2) out.push(v[e][0]);
  }
  return out;
};
const gap = (d.beats[1] - d.beats[0]) * d.score.per, a = accents(his), b = accents(her), ms = [];
for (const t of a) { const n = b.reduce((x, y) => (Math.abs(y - t) < Math.abs(x - t) ? y : x), 1e9); if (Math.abs(n - t) < gap / 2) ms.push((n - t) * 1000); }
// and the whole way: at which shift the two fit best
let best = [0, -9];
for (let k = -30; k <= 30; k++) { const v = softly(speed(her), 0.034), w = softly(speed(his), 0.034); const at = (t) => { const i = Math.round((t - v[0][0]) * 120); return v[i]?.[1] ?? 0; }; const x = w.map((p) => p[1]), y = w.map((p) => at(p[0] + k / 120)), m = (l) => l.reduce((p, q) => p + q, 0) / l.length, [mx, my] = [m(x), m(y)]; const r = x.reduce((p, q, i) => p + (q - mx) * (y[i] - my), 0) / Math.sqrt(x.reduce((p, q) => p + (q - mx) ** 2, 0) * y.reduce((p, q) => p + (q - my) ** 2, 0)); if (r > best[1]) best = [k / 0.12, r]; }
const abs = ms.map(Math.abs).sort((x, y) => x - y);
console.log(JSON.stringify({ id: s.id, accents: a.length, met: ms.length, missed: a.filter((t) => !b.some((x) => Math.abs(x - t) < gap / 2)).map((t) => +t.toFixed(2)), median: Math.round(abs[abs.length >> 1] ?? -1), worst: Math.round(abs.at(-1) ?? -1), whole: Math.round(best[0]), fit: +best[1].toFixed(2) }));
