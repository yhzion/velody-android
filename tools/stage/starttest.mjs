// The screen is never empty when a song begins: she stays on the stage until the first scene of its space stands, and is seen in every frame on her way in. When the
// song is over before that, she is still there; when he has wished her away for the song, she is not seen at all.
//   node tools/stage/starttest.mjs <rows of a song with its space, as JSON> [web folder]
import assert from 'assert/strict';
import fs from 'fs';
import { open } from './page.mjs';

const rows = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const { page, close, said } = await open({ w: 821, h: 1088, ...(process.argv[3] ? { web: process.argv[3] } : {}) });
const LEAST = 0.3; // of her or of the space that can be seen through the other

/** Runs in the page: begins the song `id` and writes down in every frame how much is to be seen of her on the stage, and of the space. */
const begin = ([rows, id, away]) => {
  const shown = (el) => {
    const { visibility, opacity } = getComputedStyle(el);
    return visibility === 'visible' ? Number(opacity) : 0;
  };
  const body = document.querySelector('#velody + canvas');
  const [space, seen] = [document.getElementById('space'), (window.seen = [])];
  const watch = () => {
    if (window.seen !== seen) return;
    seen.push([shown(body), shown(space)]);
    requestAnimationFrame(watch);
  };
  velody.receive({ type: 'music', id, position: 0, playing: true });
  __stage.handle({ type: 'moment' });
  for (const m of rows) __stage.handle({ ...m, value: { ...m.value, id, ...(m.key === 'space' && { away }) } });
  requestAnimationFrame(watch);
};
const later = (ms) => page.waitForTimeout(ms);
const inside = () => page.waitForFunction(() => seen.some((q) => !q[1]) && seen.at(-1)[1] === 1, null, { timeout: 30000 }); // the space of the song before it has to go first
const over = () => page.evaluate(() => {
  velody.receive({ type: 'music', id: '', position: 0, playing: false });
  __stage.handle({ type: 'clear' });
});
const onStage = () => page.evaluate(() => {
  const v = __stage.velodies.get('velody');
  return { stage: !!v.painter.canvas, seen: getComputedStyle(document.querySelector('#velody + canvas')).visibility };
});

await later(800);
for (const id of ['first', 'second']) {
  await page.evaluate(begin, [rows, id, []]);
  await inside();
  await later(300);
  const seen = await page.evaluate(() => seen);
  const least = Math.min(...seen.map((q) => Math.max(...q)));
  console.log(`${id}: ${seen.filter((q) => !q[1]).length} of ${seen.length} frames without the space, never less to be seen than ${least.toFixed(2)}`);
  assert.ok(least >= LEAST, `the screen is empty in ${seen.filter((q) => Math.max(...q) < LEAST).length} frames of the ${id} song`);
  assert.deepEqual(seen.at(-1), [0, 1], 'she is twice there');
}
await over();
await later(1000);
assert.deepEqual(await onStage(), { stage: true, seen: 'visible' }, 'she is not back on the stage after the song');

await page.evaluate(begin, [rows, 'short', []]);
await later(60);
assert.ok(!(await page.evaluate(() => __stage.take.stands(0))), 'the first scene stands already: this proves nothing');
await over();
await later(1000);
assert.deepEqual(await onStage(), { stage: true, seen: 'visible' }, 'she is gone with a song that ended before its first scene');

await page.evaluate(begin, [rows, 'without', ['velody']]);
await inside();
assert.equal(await page.evaluate(() => Math.max(...seen.map((q) => q[0]))), 0, 'she is seen although he has wished her away');
await close();
assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
console.log('the screen is never empty');
