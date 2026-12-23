// What sets the dances apart to somebody who sees only the drop: silhouette, travel, height, rhythm and accents, each by itself.
//   node tools/dance/looks.mjs [style ...]      for every style its nearest neighbours in each of the five, and over all
import fs from 'fs';
import path from 'path';
import { load } from './score.mjs';

const { Repertoire, sample } = await load('dance.js');
const { Body, AT } = await load('body.js');
const WEB = path.join(path.dirname(new URL(import.meta.url).pathname), '../../backend/stage/web');
const known = new Repertoire(async (f) => (fs.existsSync(`${WEB}/${f}`) ? JSON.parse(fs.readFileSync(`${WEB}/${f}`)) : null));
await known.ready;

const FPS = 16; // looks per count
const mean = (l) => l.reduce((a, b) => a + b, 0) / l.length;
const sd = (l) => Math.sqrt(mean(l.map((v) => (v - mean(l)) ** 2)));
const pct = (l, p) => [...l].sort((a, b) => a - b)[Math.min(l.length - 1, Math.floor(l.length * p))];

/** The five of a move, as numbers. */
function look(name) {
  const move = known.move(name), body = new Body(), track = [];
  for (let i = 0; i < 8 * FPS; i++) {
    const c = i / FPS, round = Math.floor(c / move.counts);
    sample(move, c - round * move.counts, round % 2 === 1, body.pose);
    for (let k = 0; k < (i ? 2 : 14); k++) body.solve();
    track.push({ x: body.x, top: body.y + body.edge[1] - body.y, low: body.edge[3], y: body.y, a: body.angle, h: body.high, w: body.wide, near: body.near, s: [...body.shape.slice(0, 8)], yaw: Math.atan2(body.pose[AT.face], body.pose[AT.face + 2]) });
  }
  const of = (f) => track.map(f);
  const speed = track.slice(1).map((q, i) => Math.hypot((q.x - track[i].x) / 60, (q.y - track[i].y) / 60, q.a - track[i].a, 2 * (q.h - track[i].h), Math.min(1, Math.abs(q.yaw - track[i].yaw)) * 0.4) * FPS);
  const phase = (n) => { let [c, s] = [0, 0]; speed.forEach((v, i) => { c += v * Math.cos((2 * Math.PI * n * i) / FPS); s += v * Math.sin((2 * Math.PI * n * i) / FPS); }); return Math.hypot(c, s) / (speed.reduce((a, b) => a + b, 0) || 1); };
  const tilt = of((q) => Math.atan2(Math.sin(q.a), Math.cos(q.a)));
  return {
    silhouette: [mean(tilt.map(Math.abs)) * 1.5, mean(of((q) => q.w / q.h)), sd(of((q) => q.w / q.h)), mean(of((q) => Math.abs(q.s[2] - q.s[1]) / 20)), mean(of((q) => q.s[7] - q.s[4])) * 2],
    travel: [(pct(of((q) => q.x), 0.98) - pct(of((q) => q.x), 0.02)) / 30, mean(of((q) => Math.abs(q.yaw))) / 1.2, (pct(of((q) => q.near), 0.98) - pct(of((q) => q.near), 0.02)) * 4],
    height: [mean(of((q) => q.h)) * 3, sd(of((q) => q.h)) * 6, pct(of((q) => -q.y - (q.h - 1) * -60), 0.95) / 25],
    rhythm: [phase(0.5) * 3, phase(1) * 3, phase(2) * 3, phase(0.25) * 3],
    accents: [mean(speed) / 1.5, pct(speed, 0.95) / (mean(speed) + 0.1) / 2, speed.filter((v) => v < 0.12).length / speed.length * 2],
  };
}
const five = ['silhouette', 'travel', 'height', 'rhythm', 'accents'];
const all = Object.fromEntries(Object.entries(known.styles).map(([style, names]) => [style, (known.show[style] ?? names.slice(0, 3)).map(look)]));
const far = (a, b) => Math.hypot(...a.map((v, i) => v - b[i])) / Math.sqrt(a.length);
/** Of two dances: how far apart their moves are, each against the nearest of the other. */
const between = (a, b, kind) => mean([...all[a].map((m) => Math.min(...all[b].map((n) => kind(m, n)))), ...all[b].map((m) => Math.min(...all[a].map((n) => kind(m, n))))]);
const kinds = Object.fromEntries(five.map((k) => [k, (m, n) => far(m[k], n[k])]));
kinds.all = (m, n) => Math.hypot(...five.map((k) => far(m[k], n[k])));
const styles = Object.keys(all);
const wanted = process.argv.slice(2);
for (const s of wanted.length ? wanted : styles) {
  const near = (k) => styles.filter((o) => o !== s).map((o) => [between(s, o, kinds[k]), o]).sort((a, b) => a[0] - b[0]);
  console.log(`${s.padEnd(13)} ${near('all').slice(0, 3).map(([d, o]) => `${o} ${d.toFixed(2)}`).join(', ').padEnd(56)} | ${five.map((k) => `${k} ${near(k)[0][1]} ${near(k)[0][0].toFixed(2)}`).join(', ')}`);
}
const nearest = styles.map((s) => Math.min(...styles.filter((o) => o !== s).map((o) => between(s, o, kinds.all))));
console.log(`distance to the nearest other dance: least ${Math.min(...nearest).toFixed(2)}, median ${pct(nearest, 0.5).toFixed(2)}`);
