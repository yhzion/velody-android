// The letters without a page: that a word stands where it can be read while it is sung, whatever anybody wrote about it; that what
// lies about is the same after a late frame and after a jump; and that nothing written gets past the limits.
//   node tools/stage/typetest.mjs          (from backend/tests/test_stage_letters.py)
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const web = path.join(here, '../../backend/stage/web');
const { core, ready } = await import(path.join(web, 'core.js'));
const { MOST } = await import(path.join(web, 'tumble.js'));
const { Glyph, NAMES, Type, read } = await import(path.join(web, 'type.js'));
const { SIGNS, points, trace } = await import(path.join(web, 'signs.js'));
const { field, N } = await import(path.join(web, 'field.js'));
await ready(fs.readFileSync(path.join(web, 'core.wasm')));

// Letters that need no font: a square with a hole, a bar with a dot, a tall one, a wide one.
const box = (x, y, w, h) => [x, y, x + w, y, x + w, y + h, x, y + h];
const shapes = [
  { w: 900, p: [{ c: [[box(50, -750, 800, 800), [250, -550, 250, -150, 650, -150, 650, -550]]], h: [box(50, -750, 800, 800)] }] },
  { w: 900, p: [{ c: [[box(60, -760, 420, 420)]], h: [box(60, -760, 420, 420)] }, { c: [[box(560, -780, 240, 860)]], h: [box(560, -780, 240, 860)] }, { c: [[box(60, -240, 420, 280)]], h: [box(60, -240, 420, 280)] }] },
  { w: 300, p: [{ c: [[box(60, -800, 180, 900)]], h: [box(60, -800, 180, 900)] }] },
  { w: 1300, p: [{ c: [[box(40, -500, 1220, 480)]], h: [box(40, -500, 1220, 480)] }] },
];
const glyphs = shapes.map((s, k) => Object.assign(new Glyph(String(k), s), { slot: k }));
const beats = { beats: Array.from({ length: 200 }, (_, i) => 0.25 + i * 0.5), downbeats: Array.from({ length: 50 }, (_, i) => i * 4), sections: [0, 12, 24], fps: 10, bass: Array(1000).fill(0.8) };

/** A song of lines two seconds long, each with words of the letters above. */
function song(how, { box: b = { x: 60, y: 120, w: 700, h: 420 }, lines = 12, extra = {} } = {}) {
  const type = new Type();
  type.size(821, 1088);
  type.music(beats);
  for (const g of glyphs) g.slot = shapes.indexOf(g.shape);
  for (let n = 0; n < lines; n++) {
    const t = 1 + n * 2;
    type.line({
      name: `l${n}`, box: b, until: t + 1.9, in: '', hold: '', out: '', ...(typeof how === 'function' ? how(n) : { in: how, hold: how, out: how }), ...extra,
      words: [0, 1, 2].map((k) => ({
        text: `w${k}`, size: k === 1 ? 2.2 : 1, t: t + k * 0.45, end: t + k * 0.45 + 0.4,
        letters: Array.from({ length: 2 + ((n + k) % 3) }, (_, i) => ({ glyph: glyphs[(n + k + i) % 4], t: t + k * 0.45 + i * 0.08 })),
      })),
    });
  }
  return type;
}
const P = {};
const tests = {
  'whatever is written about it, a word can be read while it is sung'() {
    const wild = { in: 'from:9,-9 law:spiral spin:99 time:88 spread:55 size:900 far:-99999 yaw:77 melt:44 lead:99', hold: 'turn:400 lean:9 bend:50 wave:99 sway:999 stretch:99>0 wide:0 weight:50 yaw:9 pitch:9 shake:99 drift:9,9 zoom:0>99 melt:9', out: 'when:word g:99,99 burst:999 late:-9' };
    for (const how of [...Object.keys(NAMES), wild]) {
      const type = song(typeof how === 'string' ? how : () => how, { lines: 6 });
      for (const l of type.order) for (const w of l.words) for (const t of [w.t + 0.001, (w.t + w.end) / 2, w.end - 0.01]) {
        assert.ok(t < w.release, `${JSON.stringify(how)}: let go before it was sung`);
        for (const c of w.letters) {
          if (t < c.t) continue;
          type.pose(l, w, c, null, t, P);
          assert.ok(P.see > 0.9 && P.wipe > 0.9, `${JSON.stringify(how)}: not there`);
          assert.ok(Math.abs(P.a) < 0.75, `${JSON.stringify(how)}: lies on its side, ${P.a}`);
          assert.ok(Math.cos(P.yaw) > 0.7 && Math.cos(P.pitch) > 0.7, `${JSON.stringify(how)}: turned away`);
          assert.ok(P.sx > 0.3 && P.sy > 0.3, `${JSON.stringify(how)}: squeezed to nothing`);
        }
      }
    }
  },

  'what lies about never stays on a word that is being read'() {
    const type = song('drop', { box: { x: 80, y: 560, w: 660, h: 420 } });
    const since = new Map();
    let longest = 0;
    let ever = 0;
    for (let t = 0; t < 11.9; t += 1 / 60) {
      type.step(t);
      for (let i = 0; i < MOST; i++) {
        const b = type.body[i];
        if (!b) continue;
        ever++;
        const [x, y] = [type.world.x[i], type.world.y[i]];
        const on = type.words(t).some((w) => t > w.t && Math.min(x - w.x, w.x + w.w - x, y - w.y, w.y + w.h - y) > 14);
        since.set(b, on ? (since.get(b) ?? 0) + 1 : 0);
        longest = Math.max(longest, since.get(b));
      }
    }
    assert.ok(ever > 100);
    assert.ok(longest <= 12, `a letter lay on a word for ${longest} frames`);
  },

  'a late frame and a jump change nothing'() {
    for (const how of ['drop', 'shatter', 'blow', 'magnet', 'ribbon']) for (const end of [14.2, 17.3, 20]) {
      const marks = ['even', 'late', 'jump', 'back'].map((way) => {
        const type = song(how);
        if (way === 'even') for (let t = 0; t < end; t += 1 / 60) type.step(t);
        if (way === 'late') for (let t = 0, k = 0; t < end; t += [1 / 60, 0.21, 1 / 120, 0.05][k++ % 4]) type.step(t, 1e9);
        if (way === 'back') for (let t = 0; t < 23; t += 1 / 60) type.step(t);
        for (let k = 0; k < 4000 && (!k || type.tick < type.want); k++) type.step(end, 0.3);
        assert.equal(type.tick, type.want, 'it never caught up');
        return type.mark();
      });
      assert.notEqual(marks[0], 17, `${how}: nothing lies about at ${end}, so nothing was compared`);
      assert.deepEqual(marks, Array(4).fill(marks[0]), `${how} at ${end}`);
    }
  },

  'a line makes room for the next one in its place, and not before it has been sung'() {
    const type = song('still');
    for (const [i, l] of type.order.entries()) for (const w of l.words) {
      assert.ok(w.release > w.end);
      for (const o of type.order[i + 1]?.words ?? []) {
        const meets = w.box.x0 < o.box.x1 && o.box.x0 < w.box.x1 && w.box.y0 < o.box.y1 && o.box.y0 < w.box.y1;
        assert.ok(!meets || o.letters.every((c) => c.from >= Math.min(w.release - 0.05, c.T - 0.11)), 'it flies over what is still sung');
        assert.ok(!meets || w.release <= Math.max(w.end + 0.081, o.T), 'it stands where the next one comes');
      }
    }
  },

  'letters land on her and on the things of the scene'() {
    const rest = (prepare) => {
      const type = song('drop', { lines: 1, box: { x: 200, y: 60, w: 420, h: 260 }, extra: { out: 'g:0,1 stay:10 hop:0' } });
      prepare(type);
      for (let t = 0; t < 6.5; t += 1 / 60) type.step(t);
      const at = type.body.flatMap((b, i) => (b ? [[type.world.x[i], type.world.y[i]]] : []));
      assert.ok(at.length > 4, 'nothing fell');
      return at;
    };
    const lowest = (at) => Math.min(...at.map((p) => p[1]));
    const alone = lowest(rest(() => {}));
    const thing = rest((type) => type.things.c.set([410, 800, 500, 200]) ?? (type.things.n = 1));
    assert.ok(lowest(thing) < 720 && alone > 780, `the highest letter lies at ${lowest(thing).toFixed(0)}, without the thing at ${alone.toFixed(0)}`);
    for (const [x, y] of thing) assert.ok(!(Math.abs(x - 410) < 190 && Math.abs(y - 800) < 70), 'a letter lies in the thing');
    const her = rest((type) => type.her.c.set([410, 800, 150]) ?? (type.her.n = 1));
    for (const [x, y] of her) assert.ok(Math.hypot(x - 410, y - 800) > 130, 'a letter lies in her');
  },

  'nothing leaves the world, and there is never too much of it'() {
    const type = song('shatter', { lines: 16 });
    for (let t = 0; t < 33; t += 1 / 60) {
      type.step(t);
      const n = type.body.filter(Boolean).length;
      assert.ok(n <= 30, `${n} bodies`);
      for (let i = 0; i < MOST; i++) if (type.body[i]) assert.ok(Number.isFinite(type.world.x[i]) && type.world.y[i] < 1088 + 60, `a body at ${type.world.x[i]}, ${type.world.y[i]}`);
      assert.ok(type.count * 48 <= type.pieces.length);
    }
  },

  'a new part of the song begins with an empty floor'() {
    const type = song('drop');
    for (let t = 0; t < 11.95; t += 1 / 60) type.step(t);
    const before = type.body.filter(Boolean).length;
    for (let t = 11.95; t < 12.05; t += 1 / 60) type.step(t);
    assert.ok(before > 5, `${before} letters lay there`);
    assert.ok(type.body.filter((b) => b && b.t < 11.9).length === 0);
  },

  'a line stays whole until its last word has been sung'() {
    for (const out of ['when:word', 'when:sung late:-4', 'each:shard burst:2', '']) {
      const type = song(() => ({ in: '', hold: '', out }));
      for (const l of type.order) for (const w of l.words) assert.ok(w.release >= Math.max(...l.words.map((o) => o.end)), out);
    }
  },

  'nothing of an old line can be seen where a new one is read'() {
    for (const out of ['still', 'melt', 'echo', 'g:0,0 drag:6 stay:9', 'drop', 'shatter']) {
      const type = song(() => ({ in: 'still', hold: 'echo:3', out }));
      const put = type.put.bind(type);
      for (let t = 0; t < 11.9; t += 1 / 60) {
        const old = [];
        type.put = (glyph, piece, pose, em, color, seed) => {
          if (type.drawing && pose.see > 0.08) old.push([pose.x, pose.y]);
          put(glyph, piece, pose, em, color, seed);
        };
        const debris = type.debris;
        type.debris = (...a) => ((type.drawing = true), debris.apply(type, a), (type.drawing = false));
        type.step(t);
        delete type.debris;
        const line = type.order.find((l) => t > l.begins + 0.15 && t < l.gone);
        for (const [x, y] of line ? old : []) for (const w of line.words) assert.ok(!(x > w.box.x0 && x < w.box.x1 && y > w.box.y0 && y < w.box.y1), `${out}: an old letter at ${t.toFixed(2)} s`);
      }
    }
  },

  'a line that clears the picture is gone before the next one is seen, wherever that stands'() {
    for (const places of [[120, 120], [80, 640]]) {
      const type = song((n) => ({ in: n % 2 ? 'magnet' : 'float', hold: '', out: 'still clear:1', box: { x: 60, y: places[n % 2], w: 700, h: 360 } }), { lines: 6 });
      type.order.forEach((l, i) => {
        const next = type.order[i + 1];
        if (!next) return;
        const read = Math.max(...l.words.flatMap((w) => w.letters.map((c) => c.t)));
        assert.ok(l.gone >= read + 0.1, 'it goes before it can be read');
        for (const w of next.words) for (const c of w.letters) assert.ok(c.T <= w.t, 'a letter comes after it is sung');
        assert.ok(next.from >= l.gone + 0.1, `line ${i}: gone ${l.gone}, the next from ${next.from}`);
      });
    }
  },
  'only the last line lies about'() {
    const type = song('drop');
    for (let t = 0; t < 11.9; t += 1 / 60) {
      type.step(t);
      const old = type.body.filter((b) => b && t - b.t > 3.2);
      assert.ok(!old.length, `at ${t.toFixed(1)} s a letter has been lying there for ${old[0] && (t - old[0].t).toFixed(1)} s`);
    }
  },

  'a jump shows its words at once'() {
    const type = song('drop');
    type.step(21.6, 0.01);
    assert.ok(type.count - type.behind >= 4);
  },

  'words keep to their place and off each other'() {
    for (const set of ['fill', 'even', 'left', 'stairs', 'column']) for (const b of [{ x: 40, y: 80, w: 740, h: 300 }, { x: 500, y: 400, w: 280, h: 560 }]) {
      const type = song('still', { box: b, extra: { set } });
      for (const l of type.order) {
        for (const w of l.words) assert.ok(w.box.x0 > l.box.x - 3 && w.box.x1 < l.box.x + l.box.w + 3 && w.box.y0 > l.box.y - 3 && w.box.y1 < l.box.y + l.box.h + 3, `${set}: outside`);
        for (const [i, a] of l.words.entries()) for (const c of l.words.slice(i + 1)) assert.ok(Math.min(a.box.x1, c.box.x1) - Math.max(a.box.x0, c.box.x0) < 2 || Math.min(a.box.y1, c.box.y1) - Math.max(a.box.y0, c.box.y0) < 2, `${set}: two words on each other`);
      }
    }
  },

  'a word that grows or becomes a drawing covers no other word'() {
    for (const hold of ['stretch:1>3 beat:0', 'zoom:1>1.6', 'wide:2', 'stretch:3 wide:2 zoom:1.6']) for (const set of ['fill', 'left', 'stairs']) {
      const type = song(() => ({ in: 'still', hold, out: 'still' }), { extra: { set }, lines: 6 });
      for (const l of type.order) {
        const boxes = l.words.map((w) => {
          const b = { x0: Infinity, x1: -Infinity, y0: Infinity, y1: -Infinity };
          for (const c of w.letters) {
            type.pose(l, w, c, null, w.release - 0.001, P);
            const [hw, hh] = [((c.glyph.x1 - c.glyph.x0) / 2000) * c.em * P.sx, ((c.glyph.y1 - c.glyph.y0) / 2000) * c.em * P.sy];
            Object.assign(b, { x0: Math.min(b.x0, P.x - hw), x1: Math.max(b.x1, P.x + hw), y0: Math.min(b.y0, P.y - hh), y1: Math.max(b.y1, P.y + hh) });
          }
          return b;
        });
        for (const [i, a] of boxes.entries()) for (const b of boxes.slice(i + 1)) {
          const [x, y] = [Math.min(a.x1, b.x1) - Math.max(a.x0, b.x0), Math.min(a.y1, b.y1) - Math.max(a.y0, b.y0)];
          assert.ok(Math.min(x, y) < 12, `${set}, ${hold}: ${x.toFixed(0)} by ${y.toFixed(0)} px on each other`);
        }
      }
    }
    const type = song(() => ({ in: '', hold: '', out: '' }), { lines: 1 });
    const l = type.order[0];
    l.words[1].as = 'sun';
    type.line(l);
    const [w, half] = [l.words[1], l.words[1].drawing / 2];
    const [x, y] = [(w.box.x0 + w.box.x1) / 2, (w.box.y0 + w.box.y1) / 2];
    for (const o of l.words) if (o !== w) assert.ok(Math.min(x + half, o.box.x1) - Math.max(x - half, o.box.x0) < 3 || Math.min(y + half, o.box.y1) - Math.max(y - half, o.box.y0) < 3, 'the drawing covers a word');
  },

  'a place that is too small gets larger'() {
    const type = song('still', { box: { x: 700, y: 900, w: 60, h: 30 } });
    for (const l of type.order) for (const w of l.words) for (const c of w.letters) {
      assert.ok(c.em >= 26, `${c.em.toFixed(0)} px`);
      assert.ok(w.box.x0 >= 0 && w.box.x1 <= 821 && w.box.y1 <= 1088);
    }
  },

  'an echo does not sound over the next word'() {
    const type = song(() => ({ in: 'still', hold: 'echo:5 gap:0,.8', out: 'still' }), { extra: { set: 'fill' }, box: { x: 200, y: 80, w: 330, h: 900 } });
    const l = type.order.find((x) => x.words.at(-1).box.y0 > x.words[0].box.y1);
    assert.ok(l, 'no line has its words under each other');
    assert.ok(!l.words[0].echoes && l.words.at(-1).echoes);
  },

  'every number is held within its limits, and what is no number is no number'() {
    assert.deepEqual(read('stretch:1>99 beat:-4', 'hold'), { stretch: [[1, 3.2]], beat: [[0, 0]] });
    assert.deepEqual(read('melt:.02> .7', 'hold').melt, [[0.02, 0.12]]);
    assert.equal(read('url(http://x) from:<b>', 'in').from, undefined);
    assert.ok(read('wave', 'hold').wave[0][0] > 0);
    assert.equal(points('M0 0 L10 url(x)'), null);
    assert.equal(points(`M0 0 ${'L1 1 '.repeat(900)}`), null);
  },

  'every drawing has a body'() {
    for (const [name, d] of Object.entries(SIGNS)) assert.ok(trace(d)?.p[0].h[0].length >= 6, name);
  },

  'the field of a letter is its shape'() {
    const g = glyphs[0];
    const f = field(core(), g, N);
    const at = (x, y, channel = 3) => {
      const v = f[(Math.round(((y - g.cy + g.half) / (2 * g.half)) * N - 0.5) * N + Math.round(((x - g.cx + g.half) / (2 * g.half)) * N - 0.5)) * 4 + channel];
      const e = (v >> 10) & 31;
      return e ? (v & 0x8000 ? -1 : 1) * 2 ** (e - 15) * (1 + (v & 1023) / 1024) : 0;
    };
    assert.ok(Math.abs(at(150, -350) - 0.1) < 0.008, `in the middle of a stroke 200 wide: ${at(150, -350)}`);
    assert.ok(at(450, -350) < -0.15, 'the hole is a hole');
    assert.ok(Math.abs(at(-50, -350) + 0.1) < 0.008, 'outside it is as far as it is');
  },
};
let failed = 0;
for (const [name, test] of Object.entries(tests)) {
  try {
    test();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message.split('\n').slice(0, 6).join(' ')}`);
  }
}
process.exit(failed ? 1 : 0);
