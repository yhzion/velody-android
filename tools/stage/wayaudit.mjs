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
const rows = fs.readFileSync(args[0], 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
const music = rows.filter((m) => m.type === 'data' && m.key === 'music').at(-1).value;
const plans = rows.filter((m) => m.type === 'space').map((m) => ({ from: m.from, plan: m.plan }));
let took = performance.now();
const way = new Way(planned({ music, plans, screen: { w, h } }));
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
    let [all, inside, hidden] = [0, 0, 0];
    const by = {};
    for (const u of [0.05, 0.3, 0.55, 0.8, 1]) {
      const cam = way.at(b.t0 + (b.read - b.t0) * u, s);
      for (let i = 0; i < 9; i++) for (let j = 0; j < 4; j++) {
        const p = [b.x - Math.sin(b.facing) * bw * (i / 8 - 0.5) * 0.96, b.y0 + (b.h - bh) / 2 + bh * (0.06 + (j / 3) * 0.88), b.z + Math.cos(b.facing) * bw * (i / 8 - 0.5) * 0.96];
        const q = way.seen(cam, p);
        all++;
        if (q[2] > 0.2 && Math.abs(q[0] / q[2]) < tx && Math.abs(q[1] / q[2]) < ty) inside++;
        const hit = stones.find(([name, o]) => name !== `host ${b.n}` && meets(o, ...cam.eye, p[0] - cam.eye[0], p[1] - cam.eye[1], p[2] - cam.eye[2]) < 0.985);
        if (hit) {
          hidden++;
          by[hit[0]] = (by[hit[0]] ?? 0) + 1;
        }
      }
    }
    const row = `  L${b.n} ${b.on} ${b.t0.toFixed(1)} score ${b.score.toFixed(1)} fit ${b.fit.toFixed(2)} in the picture ${((100 * inside) / all).toFixed(0)} % hidden ${((100 * hidden) / all).toFixed(0)} % ${hidden ? JSON.stringify(by) : ''}`;
    if (inside < all * 0.93 || hidden > all * 0.03) bad.push(row);
    if (args.includes('--all')) console.log(row);
  }
}
console.log(`laid in ${took.toFixed(0)} ms; lines stand ${JSON.stringify(kinds)}`);
console.log(bad.length ? `NOT WHOLE (${bad.length}):\n${bad.join('\n')}` : 'every line is whole while it is sung');
