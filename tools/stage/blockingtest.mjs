// Proves of her part in a song's take (web/blocking.js), without a page, that it is staged: she has one size in a scene and is smaller only on her way through a
// link into another measure; she walks around nothing and through nothing, because the things and the words were put where her way is free; she is in the picture,
// whole, and large enough for her fingers to be read; and the same song is staged in the same way again.
//   node tools/stage/blockingtest.mjs <songs with their spaces: a list of the rows of each, as JSON> [--list]
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { R } from '../../backend/stage/web/blocking.js';
import { boxes } from '../../backend/stage/web/forms.js';
import { planned, RATE, Way } from '../../backend/stage/web/way.js';

const songs = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const list = process.argv.includes('--list');
const SCREENS = [[475, 405], [1088, 550]]; // what the title and the controls leave of the folded and of the open phone
const QUICK = 5; // m/s
const LEAST = 50; // css px across her body

const rowsOf = (way, s) => Array.from({ length: s.n }, (_, i) => way.read(s, 'she', s.t + i / RATE, [0, 0, 0, 0, 0], 5));
/** How far a point is from a solid. */
const apart = (b, p) => Math.hypot(...[[b.ax, b.hx], [b.ay, b.hy], [b.az, b.hz]].map(([a, half]) =>
  Math.max(0, Math.abs((p[0] - b.x) * a[0] + (p[1] - b.y) * a[1] + (p[2] - b.z) * a[2]) - half)));

const worst = { inside: [0], quick: [0], gone: [0], small: [0], lost: [Infinity], afloat: [0] };
for (const rows of songs) for (const [w, h] of SCREENS) {
  const of = (key) => rows.find((m) => m.key === key).value;
  const make = () => new Way(planned({ music: of('music'), plan: of('space'), screen: { w, h } }));
  const [way, again] = [make(), make()];
  const name = `${of('music').title} ${w}x${h}`;
  const { tx, ty } = way.lens;
  let [n, inside, gone, small] = [0, 0, 0, 0];
  const through = {};
  for (const s of way.scenes) {
    const she = rowsOf(way, s);
    assert.deepEqual(rowsOf(again, again.scenes[s.k]), she, `${name}: staged otherwise the second time`);
    // One size, but for a link into a smaller or out of a smaller world: there it goes only one way.
    const [first, last] = [she.findIndex((q) => q[3] > R - 1e-3), she.findLastIndex((q) => q[3] > R - 1e-3)];
    const before = way.scenes[s.k - 1]?.leave?.kind;
    const blend = /out|lift/.test(s.leave?.kind) ? she.length - 0.8 * RATE : Infinity; // the link is smoothed into the end of a scene, while the camera flies away from her
    she.slice(first, last + 1).forEach((q, i) => assert.ok(Math.abs(q[3] / R - 1) < (first + i > blend ? 0.12 : 0.003), `${name}: her size is ${(q[3] / R).toFixed(3)} at ${(s.t + (first + i) / RATE).toFixed(1)} s, in the middle of scene ${s.k}`));
    if (!/out|lift/.test(before)) assert.equal(first, 0, `${name}: she begins scene ${s.k} in another size, after ${before}`);
    if (!/into|onto/.test(s.leave?.kind)) assert.equal(last, s.n - 1, `${name}: she ends scene ${s.k} in another size, before ${s.leave?.kind}`);
    for (let i = 1; i < s.n; i++) {
      if (i <= first) assert.ok(she[i][3] >= she[i - 1][3] - 1e-6, `${name}: she shrinks on her way into scene ${s.k}`);
      if (i > last) assert.ok(she[i][3] <= she[i - 1][3] + 1e-6, `${name}: she grows on her way out of scene ${s.k}`);
      const v = Math.hypot(she[i][0] - she[i - 1][0], she[i][2] - she[i - 1][2]) * RATE;
      if (i > first && i < (last === s.n - 1 ? last : s.n - 2 * RATE) && v > worst.quick[0]) worst.quick = [v, name, +(s.t + i / RATE).toFixed(1)]; // but for the leap into the link
    }
    // What stands there, without the things of the links: through those she is meant to go.
    const own = { ...s.own, ground: { relief: 0, ...s.own.ground } };
    const link = (it) => (it.name === s.thing && s.stand && it.x === s.stand.x) || (s.stand0 && it.x === s.stand0.x && it.z === s.stand0.z);
    const solid = way.things(s, own).filter((it) => !link(it)).flatMap((it) => boxes(it, own.matters).filter((b) => (b.thin ?? 1) >= 0.45).map((b) => ({ b, name: it.name })));
    for (const board of s.boards) for (const it of way.host(board)) for (const b of boxes(it, { board: { glow: 0 } })) solid.push({ b, name: 'words', board });
    for (let i = first; i <= last; i += 3) {
      const t = s.t + i / RATE;
      if (t > way.duration) break;
      const [x, y, z, r, leap] = she[i];
      n++;
      const hit = solid.find(({ b, board }) => (!board || (t > (board.shown ?? 0) - 0.3 && t < (board.till ?? Infinity) + 0.3)) && apart(b, [x, y + leap + 2 * r, z]) < 0.55 * r);
      if (hit) inside++, through[hit.name] = (through[hit.name] ?? 0) + 1;
      const seen = way.seen(way.at(t, s), [x, y + leap + 2 * r, z]);
      if (seen[2] < 0.2 || Math.abs(seen[0] / seen[2]) + r / seen[2] > tx * 1.02 || Math.abs(seen[1] / seen[2]) > ty) gone++;
      else if ((r / seen[2] / tx) * w < LEAST) small++;
    }
    // On her way to the thing through which she leaves she becomes smaller only as the camera comes near for good, and rises from the ground only before that thing.
    if (/into|onto/.test(s.leave?.kind)) for (let i = last + 1; i < s.n - 2.5 * RATE; i++) {
      const [t, [x, y, z, r, leap]] = [s.t + i / RATE, she[i]];
      const px = (r / way.seen(way.at(t, s), [x, y + leap + 2 * r, z])[2] / tx) * w;
      if (px > 0 && px < worst.lost[0]) worst.lost = [px, name, +t.toFixed(1)];
      const off = Math.hypot(x - s.leave.at[0], z - s.leave.at[2]);
      if (y > 0.2 && !leap && off > worst.afloat[0]) worst.afloat = [off, name, +t.toFixed(1)];
    }
  }
  for (const [key, v] of Object.entries({ inside, gone, small })) if (v / n > worst[key][0]) worst[key] = [v / n, name];
  if (list) console.log(name, way.scenes.map((s) => s.leave?.kind ?? 'end').join(' '), JSON.stringify({ inside: +(inside / n).toFixed(4), gone: +(gone / n).toFixed(4), small: +(small / n).toFixed(4), through }));
}
console.log(JSON.stringify(worst));
assert.ok(worst.inside[0] < 0.005, `she is inside a thing: ${worst.inside}`);
assert.ok(worst.quick[0] < QUICK, `she rushes: ${worst.quick}`);
assert.ok(worst.gone[0] < 0.03, `she is not whole in the picture: ${worst.gone}`);
assert.ok(worst.small[0] < 0.05, `she is too small for her fingers to be read: ${worst.small}`);
assert.ok(worst.lost[0] > 45, `she is lost on her way to a door, px across: ${worst.lost}`);
assert.ok(worst.afloat[0] < 4, `she floats, m from the door: ${worst.afloat}`);
console.log('she is staged');
