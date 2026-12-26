// What was on the screen before a song does not stay over it: an answer, a lesson that is over, her own world, in the order in which they come and for a page
// that comes late; and nothing of it is back when the song is over. What he wishes away is away.
//   node tools/stage/staystest.mjs [web folder]
import assert from 'assert/strict';
import { open } from './page.mjs';
import { song as beats } from './dancetest.mjs';

const { page, close, said } = await open({ w: 475, h: 751, ...(process.argv[2] ? { web: process.argv[2] } : {}) });
const say = (...list) => page.evaluate((list) => list.forEach((m) => __stage.handle(m)), list);
const cue = (stream, xml) => ({ type: 'cue', stream, xml });
const stream = (id, state) => ({ type: 'stream', id, state });
const text = (id, place, words) => cue('q', `<cue id="${id}" layer="text" place="${place}"><p>${words}</p></cue>`);
const answer = [{ type: 'moment' }, stream('q', 'start'), cue('q', '<cue id="scene" op="scene" palette="#101820 #f0e0c0 #c08040 #806040 #ffffff" ink="#ffffff" bg="#101820"></cue>'),
  cue('q', '<cue op="velody" id="velody" place="0 0.7 0.5 0.25"><text x="0" y="96">모자</text></cue>'),
  text('lead', '0.1 0.1 0.8 0.2', '우산 챙기세요'), text('aside', '0.6 0.8 0.3 0.1', '네 우산도'), cue('q', '<cue id="late" layer="text" at="+60s" place="0.1 0.5 0.8 0.1"><p>나중에</p></cue>'), stream('q', 'end')];
const lesson = [{ type: 'moment' }, stream('q', 'start'), text('title', '0.1 0.03 0.8 0.08', '원의 넓이'),
  cue('q', '<cue id="board" layer="art" place="0.1 0.15 0.8 0.4"><svg viewBox="0 0 100 100"><g data-id="a" data-in="draw"><path d="M10 10L90 90" stroke="#fff"/></g></svg></cue>'),
  cue('q', '<cue id="lead" layer="text" split="words" place="0.1 0.6 0.8 0.2"><p data-line="10">반지름을 두 번 곱해요</p></cue>'),
  cue('q', '<cue id="buttons" layer="front" place="0.1 0.85 0.8 0.1"><button data-do="next">다음</button></cue>'),
  { type: 'lesson', stream: 'q', acts: { 10: [['in', 'a']] } }, { type: 'saying', stream: 'q', done: true }];
const world = [{ type: 'clear' }, { type: 'moment' }, stream('rest', 'start'), cue('rest', '<cue id="world" layer="back" place="full"><div style="position:absolute;inset:0;background:#e9eef0"></div></cue>'), stream('rest', 'end')];
const music = beats();
const song = (id) => [{ type: 'moment' }, stream('song', 'start'), { type: 'data', key: 'music', value: { ...music, id, title: '노래', lyrics: [] } }];
const plays = (id, playing = true) => page.evaluate(([id, playing]) => velody.receive({ type: 'music', id, position: 1000, playing }), [id, playing]);
const seen = () => page.evaluate(() => ({ cues: [...__stage.cues.values()].map((c) => c.id), marks: document.querySelectorAll('.cue:not([data-cue^="song/"]) .v-body').length, buttons: document.querySelectorAll('.cue button').length,
  waits: __stage.queue.length, worn: document.querySelectorAll('#velody text').length, lesson: !!__stage.lesson }));
const NOTHING = { cues: [], marks: 0, buttons: 0, waits: 0, worn: 0, lesson: false };

let n = 0;
for (const [what, before, there] of [['an answer', answer, 'aside'], ['a lesson that is over', lesson, 'buttons'], ['her own world', world, 'world']]) {
  await say(...before);
  await page.waitForTimeout(1800);
  assert.ok((await seen()).cues.includes(there), `${what} is on the screen`);
  await plays(`song${++n}`);
  await say(...song(`song${n}`));
  await page.waitForTimeout(1800);
  assert.deepEqual(await seen(), NOTHING, `${what} stays over the song that follows it`);
  await say(...song(`song${++n}`));
  await say(stream('song', 'end'));
  await plays('', false);
  await page.waitForTimeout(1500);
  assert.deepEqual(await seen(), NOTHING, `${what} is back when the song is over`);
}

await say(...answer, ...song('late')); // a page that comes late gets everything at once
await page.waitForTimeout(1500);
assert.deepEqual(await seen(), NOTHING, 'an answer that nobody has seen yet comes over the song');

const away = async (list) => {
  await say({ type: 'data', key: 'space', value: { id: 'last', ink: '#ffffff', palette: ['#101820', '#f0e0c0', '#c08040', '#806040', '#ffffff'], large: 1, away: list, scenes: [] } });
  return page.evaluate(() => getComputedStyle(document.getElementById('velody')).visibility);
};
await plays('last', false);
await say(...song('last'));
assert.equal(await away([]), 'visible');
assert.equal(await away(['velody']), 'hidden', 'she is in his way and stays');
await say({ type: 'clear' });
assert.equal(await page.evaluate(() => getComputedStyle(document.getElementById('velody')).visibility), 'visible', 'she is back when the song is over');
await close();
assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
console.log('nothing stays over a song');
