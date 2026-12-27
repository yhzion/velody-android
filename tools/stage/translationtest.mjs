// A translation he takes back goes from the lines that are laid already, and not only from those still to come: the server sends the `remove` cue of every line's
// Korean (`l<n>-ko`), and the page must take it from the space of the song as it takes the line itself.
//   node tools/stage/translationtest.mjs [web folder]
import assert from 'assert/strict';
import { open } from './page.mjs';

const { page, close, said } = await open({ w: 475, h: 751, ...(process.argv[2] ? { web: process.argv[2] } : {}) });
const korean = (n) => page.evaluate((n) => __stage.take.verses.cues.get(n)?.korean?.words.map((w) => w.text).join(' ') ?? null, n);
const tell = (n, text, ko) => page.evaluate(([n, text, ko]) => __stage.take.verses.tell(n, { words: [{ text }], font: 'x' }, ko), [n, text, ko]);
const remove = (id) => page.evaluate((id) => __stage.handle({ type: 'cue', stream: 'song', seq: 0, xml: `<cue op="remove" id="${id}"></cue>` }), id);

assert.ok(await page.evaluate(() => !!__stage.take?.able), 'the page has no space for songs: this proves nothing');
for (const n of [1, 3]) {
  await tell(n, `line ${n}`, false);
  await tell(n, `번역 ${n}`, true);
  assert.equal(await korean(n), `번역 ${n}`);
}
await remove('l1-ko');
assert.equal(await korean(1), null, 'the translation of the first line stays after it was taken back');
assert.equal(await korean(3), '번역 3', 'the other lines keep theirs');
await remove('l3-ko');
assert.equal(await korean(3), null);
assert.equal(await page.evaluate(() => __stage.take.verses.cues.get(1).cue.words[0].text), 'line 1', 'the line itself stays');
await close();
assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
console.log('a translation that is taken back goes');
