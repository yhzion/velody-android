// The screen is never empty when a song begins: she stays on the stage until the first scene of its space stands, and is seen in every frame on her way in. When the
// song is over before that, she is still there; when he has wished her away for the song, she is not seen at all.
//   node tools/stage/starttest.mjs <rows of a song with its space, as JSON> [web folder]
import assert from 'assert/strict';
import fs from 'fs';
import { open } from './page.mjs';
import { KEYS, read, table } from '../../backend/stage/web/moves.js';

const rows = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const { page, close, said } = await open({ w: 821, h: 1088, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--mute-audio'], ...(process.argv[3] ? { web: process.argv[3] } : {}) });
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
/** How much of her left arm, her right arm and her legs is out: the least of `ms`. */
const limbs = (ms) => page.evaluate(async (ms) => {
  const { grown } = __stage.velodies.get('velody').body, least = [1, 1, 1];
  for (const end = performance.now() + ms; performance.now() < end; await new Promise(requestAnimationFrame)) grown.forEach((g, i) => (least[i] = Math.min(least[i], g)));
  return least;
}, ms);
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
// Nobody has seen a dance to this song, and she has arms, legs and fingers all the same, also while he has stopped it.
assert.deepEqual(await limbs(1500), [1, 1, 1], 'she has no limbs in a song');
assert.equal(await page.evaluate(() => __stage.take.way.grown(1)), 1, 'no room for her limbs without a dance');
await page.evaluate(() => velody.receive({ type: 'music', id: 'second', position: 3000, playing: false }));
assert.deepEqual(await limbs(2500), [1, 1, 1], 'she loses her limbs while the song rests');
await over();
await later(1000);
assert.deepEqual(await onStage(), { stage: true, seen: 'visible' }, 'she is not back on the stage after the song');
assert.deepEqual(await limbs(100), [0, 0, 0], 'the limbs stay when the song is over');

// An old group plan with a whole dance used to bring her out of the world, even without a signature in this passage.
const move = read('8 | 0 B.9,-.3 | 2 side22 hips16,5 r.8,.7 | 4 lift26 B.5,-.8 | 6 side-20 hips-14,4 l.8,.7 | 8 B.9,-.3');
const step = { keys: KEYS, counts: move.counts, table: Buffer.from(table(move)).toString('base64') };
const point = { ...step, name: 'solo', dancers: 5, at: [18], full: { ...step, from: 0, seen: [[0, 8]] } };
await page.evaluate((point) => __stage.handle({ type: 'dance', id: 'group', plan: { point } }), point);
await page.evaluate(begin, [rows, 'group', []]);
await inside();
const dance = await page.evaluate(async () => {
  const { take, velodies, pace } = __stage;
  const v = velodies.get('velody');
  const result = { many: 0, outside: false, below: 0, rises: 0, moving: 0, poses: 0, scaleError: 0, floor: take.way.grown(1) };
  const draw = take.space.card;
  take.space.card = function (layer, view, card, flip) {
    if (!flip && v.body.at.toeL.r > 0) {
      result.scaleError = Math.max(result.scaleError, Math.abs(v.body.at.head.r / v.pos.r - 1));
      const bottom = card.at[1] + card.y[1] * (((1 - v.body.box[3] / 768) * take.painter.dpr - card.part[1]) / (card.part[3] - card.part[1]) - 0.5);
      result.below = Math.max(result.below, -bottom);
      result.rises = Math.max(result.rises, bottom);
      result.poses++;
    }
    return draw.call(this, layer, view, card, flip);
  };
  try {
    pace.to(6);
    velody.receive({ type: 'music', id: 'group', position: 900, playing: true });
    const start = performance.now();
    let last;
    while (performance.now() - start < 1900) {
      await new Promise(requestAnimationFrame);
      result.many = Math.max(result.many, velodies.size);
      result.outside ||= v.painter !== take.painter;
      if (__stage.frames % 2 && v.dancer.last !== last && last != null) result.moving++;
      last = v.dancer.last;
    }
  } finally {
    take.space.card = draw;
  }
  return result;
});
assert.equal(dance.many, 1, 'there are doubles in a group song');
assert.ok(!dance.outside && dance.poses > 4 && dance.floor === 1, `not dancing in the space: ${JSON.stringify(dance)}`);
assert.equal(await page.evaluate(() => __stage.take.way.grown(__stage.take.way.duration - 0.1)), 1, 'the framing ends on the last beat, before the song ends');
assert.ok(dance.moving > 2, 'no intermediate poses at half simulation rate');
assert.ok(dance.scaleError < 1e-6, `her body zooms independently of the camera: ${dance.scaleError}`);
assert.ok(dance.below === 0 && dance.rises > 0.04, `lost the floor or the jump: ${JSON.stringify(dance)}`);

// The finger must hit exactly one control. The phone remains the authority on what it did.
await page.evaluate(() => {
  window.actions = [];
  window.velodyNative = { postMessage(raw) {
    const m = JSON.parse(raw);
    if (m.type === 'music') actions.push(m.action);
  } };
  velody.receive({ type: 'music', id: 'group', position: 3300, playing: true, previous: true, next: true, shuffle: false, repeatOne: false });
});
await page.evaluate(() => {
  window.picks = [];
  const send = velodyNative.postMessage;
  velodyNative.postMessage = (raw) => {
    const m = JSON.parse(raw);
    if (m.type === 'selectTrack') picks.push([m.current, m.entry]);
    send(raw);
  };
  velody.receive({ type: 'music', id: 'group', entry: 4, position: 3300, playing: true, previous: true, next: true, shuffle: false, repeatOne: false });
  velody.receive({ type: 'playlist', current: 4, entries: Array.from({ length: 14 }, (_, i) => ({ key: i + 1, id: i === 3 ? 'group' : `track${i}`, title: `Track ${i}`, artist: 'Test', duration: 182000 })) });
});
const sleeve = page.locator('#player .sleeve');
await sleeve.click();
await page.locator('#playlist [aria-current=true]').waitFor();
assert.equal(await page.evaluate(() => velody.back()), true);
assert.equal(await sleeve.getAttribute('aria-expanded'), 'false');
await sleeve.click();
await page.mouse.click(710, 600);
assert.equal(await sleeve.getAttribute('aria-expanded'), 'false');
await sleeve.click();
await page.locator('#playlist [aria-current=true]').focus();
await page.keyboard.press('End');
await page.keyboard.press('Enter');
assert.deepEqual(await page.evaluate(() => picks), [[4, 14]]);
assert.deepEqual(await page.evaluate(() => actions), []);
for (const name of ['shuffle', 'previous', 'toggle', 'next', 'repeat_one']) await page.locator(`[data-play="${name}"]`).click();
await page.mouse.click(411, 588); // where the off-screen painter keeps the singer's pose, not a second tap target
await page.evaluate(() => velody.receive({ type: 'music', id: 'group', position: 3300, playing: false, previous: true, next: true, shuffle: true, repeatOne: true }));
assert.equal(await page.locator('#player [aria-pressed=true]').count(), 2);
await page.getByRole('button', { name: '이어듣기' }).click();
await page.mouse.click(720, 315);
await page.getByRole('button', { name: '재생 정지' }).click();
assert.deepEqual(await page.evaluate(() => actions), ['shuffle', 'previous', 'pause', 'next', 'repeat_one', 'pause', 'resume', 'resume', 'stop']);
await page.evaluate(() => velody.receive({ type: 'music', id: '', position: 0, playing: false }));
assert.ok(await page.locator('#player').isHidden());
assert.equal(await page.evaluate(() => __stage.media.data), null);
await over();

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
