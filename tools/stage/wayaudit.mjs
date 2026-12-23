// Looks at the way of a song without a page: what the camera sees at every line and at every bar.
//   node tools/stage/wayaudit.mjs <recording.jsonl> [--size 1088x821] [--all]
// For every line: how much of it is in the picture and how much of it is hidden, by what, while it is sung. For every scene: how long its great thing is
// to be seen, and the seconds in which the picture is empty or a near wall fills it.
import fs from 'fs';
import { boxes, meets } from '../../backend/stage/web/forms.js';
import { planned, Way } from '../../backend/stage/web/way.js';
const args = process.argv.slice(2);
const at = args.indexOf('--size');
const [w, h] = (at < 0 ? '1088x821' : args.splice(at, 2)[1]).split('x').map(Number);
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)).filter(Boolean);
const music = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
const plan0 = rows.filter((m) => m.key === 'space').at(-1).value;
let took = performance.now();
const way = new Way(planned({ music, plan: plan0, screen: { w, h } }));
took = performance.now() - took;
const { tx, ty } = way.lens;
const bad = [];
const kinds = {};
for (const s of way.scenes) {
  let ms = performance.now();
  const plan = { ...s.own, ground: { relief: 0, ...s.own.ground } };
  const items = way.things(s, plan);
  ms = performance.now() - ms;
  const stones = [...items.flatMap((it) => boxes(it, plan.matters).map((b) => [it.name, b])), ...s.boards.flatMap((b) => way.host(b).flatMap((it) => boxes(it, { board: { glow: 0 } }).map((q) => [`host ${b.n}`, q])))];
  if (s.leave?.kind === 'tilt') stones.push(['the next ground', way.wall(s)]);
  const count = {};
  for (const it of items) count[it.name] = (count[it.name] ?? 0) + 1;
  const [empty, blind] = [[], []];
  for (let t = s.t + 0.5; t < s.end - 0.5; t += 1) {
    const { eye, look, up } = way.at(t, s);
    const r = [look[1] * up[2] - look[2] * up[1], look[2] * up[0] - look[0] * up[2], look[0] * up[1] - look[1] * up[0]];
    let [full, near] = [0, 0];
    for (let i = -4; i <= 4; i++) for (let j = -3; j <= 3; j++) {
      const d = [0, 1, 2].map((c) => look[c] + (r[c] * tx * i) / 4.3 + (up[c] * ty * j) / 3.3);
      const least = Math.min(...stones.map(([, q]) => meets(q, ...eye, ...d)));
      if (least < 60) full++;
      if (least < 4) near++;
    }
    const line = s.boards.some((b) => t > b.t0 && t < b.t1);
    if (full < 6 && !line) empty.push(Math.round(t));
    if (near > 32) blind.push(Math.round(t));
  }
  console.log(`S${s.k} ${s.t.toFixed(1)}-${s.end.toFixed(1)} ${s.move} | ${s.hero ? `${s.hero.name} r ${s.heartRoom.toFixed(1)} high ${s.heartHigh.toFixed(1)}` : 'NO HERO'} | ${JSON.stringify(count)} | ${ms.toFixed(0)} ms${empty.length ? ` | empty at ${empty.join(' ')}` : ''}${blind.length ? ` | a wall at ${blind.join(' ')}` : ''}`);
  for (const b of s.boards) {
    kinds[b.on] = (kinds[b.on] ?? 0) + 1;
    const [bw, bh] = [b.w * b.fit, b.h * b.fit];
    const foot = b.y0 + (b.h - bh) * (b.on === 'hang' ? 1 : /wall|wrap/.test(b.on) ? 0.5 : 0); // as verses.js sets it on its board
    let [all, inside, hidden, hers, face, double] = [0, 0, 0, 0, 0, 0];
    const by = {};
    for (const u of [0.05, 0.3, 0.55, 0.8, 1]) {
      const t = b.t0 + (b.read - b.t0) * u;
      const cam = way.at(t, s);
      const her = way.read(s, 'she', t, [0, 0, 0, 0, 0], 5);
      const at = [her[0], her[1] + her[4] + her[3] * 1.08, her[2]];
      const h = way.seen(cam, at);
      if (h[2] > 0.3) for (const [i, j] of [[-0.4, 0.1], [0, 0.1], [0.4, 0.1], [0, 0.4]]) { // her face
        const p = at.map((v, c) => v + (c === 1 ? j * her[3] : 0) + i * her[3] * [-cam.look[2], 0, cam.look[0]][c]);
        if (stones.some(([, o]) => meets(o, ...cam.eye, ...p.map((v, c) => v - cam.eye[c])) < 0.96)) face++;
      }
      for (const o of s.boards) if (o.verse !== b.verse && t > o.shown + 0.3 && t < o.till - 0.25) { // another line in the same part of the picture
        const box = (q) => [[-0.5, 0], [0.5, 0], [-0.5, 1], [0.5, 1]].map(([i, j]) => way.seen(cam, [q.x - Math.sin(q.facing) * q.w * q.fit * i, q.y0 + q.h * q.fit * j, q.z + Math.cos(q.facing) * q.w * q.fit * i]));
        const [m, k] = [box(b), box(o)];
        if (k.some((v) => v[2] < 0.5)) continue;
        const span = (l, c) => [Math.min(...l.map((v) => v[c] / v[2])), Math.max(...l.map((v) => v[c] / v[2]))];
        if ([0, 1].every((c) => Math.min(span(m, c)[1], span(k, c)[1]) - Math.max(span(m, c)[0], span(k, c)[0]) > 0.02)) double++;
      }
      for (let i = 0; i < 9; i++) for (let j = 0; j < 4; j++) {
        const p = [b.x - Math.sin(b.facing) * bw * (i / 8 - 0.5) * 0.96, foot + bh * (0.06 + (j / 3) * 0.88), b.z + Math.cos(b.facing) * bw * (i / 8 - 0.5) * 0.96];
        const q = way.seen(cam, p);
        all++;
        if (h[2] > 0.3 && h[2] < q[2] && Math.hypot(q[0] / q[2] - h[0] / h[2], q[1] / q[2] - h[1] / h[2]) < (her[3] * 1.05) / h[2]) hers++;
        if (q[2] > 0.2 && Math.abs(q[0] / q[2]) < tx / way.zoom(t) && Math.abs(q[1] / q[2]) < ty / way.zoom(t)) inside++;
        const hit = stones.find(([name, o]) => name !== `host ${b.n}` && meets(o, ...cam.eye, p[0] - cam.eye[0], p[1] - cam.eye[1], p[2] - cam.eye[2]) < 0.985);
        if (hit) {
          hidden++;
          by[hit[0]] = (by[hit[0]] ?? 0) + 1;
        }
      }
    }
    const row = `  L${b.n} ${b.on} ${b.t0.toFixed(1)} score ${b.score.toFixed(1)} fit ${b.fit.toFixed(2)} in the picture ${((100 * inside) / all).toFixed(0)} % hidden ${((100 * hidden) / all).toFixed(0)} % ${hidden ? JSON.stringify(by) : ''}${hers ? ` behind her ${((100 * hers) / all).toFixed(0)} %` : ''}${face ? ` her face hidden ${face} of 20` : ''}${double ? ` with another line at ${double} of 5` : ''}`;
    if (inside < all * 0.93 || hidden > all * 0.03 || hers > all * 0.04 || face > 4 || double) bad.push(row);
    if (args.includes('--all')) console.log(row);
  }
}
console.log(`laid in ${took.toFixed(0)} ms; lines stand ${JSON.stringify(kinds)}`);
console.log(bad.length ? `NOT WHOLE (${bad.length}):\n${bad.join('\n')}` : 'every line is whole while it is sung');
