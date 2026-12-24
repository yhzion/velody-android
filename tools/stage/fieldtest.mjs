// The fields that core.wasm works out, against what the JavaScript before it made of the same letters and drawings (fields.json, some points of each):
// no point of a letter is further off than the last place of a half float, and Velody's liquid stands as high as it did.
//   node tools/stage/fieldtest.mjs          (from backend/tests/test_stage_letters.py)
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

// The number in 16 bits. Float16Array has it built in, but not in the Node of every machine.
const half = h => (h >> 15 ? -1 : 1) * ((h >> 10 & 31) === 31 ? (h & 1023 ? NaN : Infinity) : h >> 10 & 31 ? 2 ** ((h >> 10 & 31) - 15) * (1 + (h & 1023) / 1024) : 2 ** -14 * (h & 1023) / 1024);

const here = path.dirname(fileURLToPath(import.meta.url));
const web = path.join(here, '../../backend/stage/web');
const { core, ready } = await import(path.join(web, 'core.js'));
const { field, N } = await import(path.join(web, 'field.js'));
const { Glyph } = await import(path.join(web, 'type.js'));
const { CELL, flow, formOf, GRID, REACH, relax } = await import(path.join(web, 'liquid.js'));
await ready(fs.readFileSync(path.join(web, 'core.wasm')));
const { letters, forms } = JSON.parse(fs.readFileSync(path.join(here, 'fields.json')));

const halves = (text) => new Uint16Array(Uint8Array.from(Buffer.from(text, 'base64')).buffer);
/** What ellipses [x, y, rx, ry] cover, in ninths of a cell. */
function covered(blobs) {
  const cover = new Float32Array(GRID * GRID);
  const at = (i) => ((i + 0.5) / 3) * CELL - REACH;
  for (let y = 0; y < GRID * 3; y++) for (let x = 0; x < GRID * 3; x++) if (blobs.some(([a, b, r, s]) => ((at(x) - a) / r) ** 2 + ((at(y) - b) / s) ** 2 < 1)) cover[Math.floor(y / 3) * GRID + Math.floor(x / 3)] += 1 / 9;
  return cover;
}
/** The form as it begins, after its eighteen frames, and an outline on its way there from nothing for as long. */
function settled(blobs) {
  const form = formOf(covered(blobs));
  const first = form.f.slice();
  const [outline, speed] = [first, first].map((f) => new Float32Array(f.length));
  while (form.sweeps > 0) {
    relax(form, 5);
    flow(outline, speed, form.f, 190 / 60, Math.exp(-15 / 60), 1 / 60);
  }
  return [first, form.f, outline];
}

const tests = {
  'a letter has the field it had'() {
    for (const { name, shape, step, field: was } of letters) {
      const f = field(core(), new Glyph(name, shape), N);
      halves(was).forEach((w, i) => assert.ok(Math.abs(f[i * step] - w) <= 1, `${name}: point ${i * step} is ${f[i * step]} and was ${w}`));
    }
  },

  'a letter leaves nothing behind for the next one'() {
    const [a, b] = letters.map(({ name, shape }) => new Glyph(name, shape));
    const alone = field(core(), a, N);
    field(core(), b, N);
    assert.deepEqual(field(core(), a, N), alone);
  },

  'the liquid takes the form it took'() {
    for (const { name, blobs, step, fields } of forms) {
      settled(blobs).forEach((f, k) => Array.from(halves(fields[k]), half).forEach((w, i) => {
        const v = f[i * step];
        assert.ok(Math.abs(v - w) <= Math.abs(w) / 1024 + 2e-5, `${name}: number ${i * step} is ${v} and was ${w}`);
      }));
    }
  },

  'a drawing may reach the end of the grid'() {
    for (const f of settled([[0, -REACH, 90, 60], [REACH, REACH, 60, 60]])) assert.ok(f.every((v) => Math.abs(v) < REACH * 4));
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
