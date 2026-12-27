// What the page has to hold in a state that nobody planned, seen on the real page. One scenario at a time:
//   node tools/stage/pageguard.mjs lost      a canvas whose graphics were taken away is not seen: the browser paints it white over everything beneath it
//   node tools/stage/pageguard.mjs revive    the page that has lost her body for good comes back by itself once the browser gives the graphics again
//   node tools/stage/pageguard.mjs leaving   a cue that is taken away, or taken by the next one while it leaves, is not kept in the page
import assert from 'assert/strict';
import { open } from './page.mjs';

const scenario = process.argv[2];
/** Time in the page runs at the pace of the test: whatever the page does every second or slower, `__tick(ms)` does at once for as long as `ms` is. */
const init = () => {
  const every = [];
  const real = window.setInterval.bind(window);
  window.setInterval = (f, ms, ...rest) => {
    if (ms >= 1000) every.push({ f, ms, rest });
    return real(f, ms, ...rest);
  };
  window.__tick = (ms) => every.forEach(({ f, ms: each, rest }) => { for (let n = Math.floor(ms / each); n > 0; n -= 1) f(...rest); });
};
const { page, close, said } = await open({ w: 475, h: 751, init });
const say = (...list) => page.evaluate((list) => list.forEach((m) => __stage.handle(m)), list);
const cue = (xml) => ({ type: 'cue', stream: 'q', xml });
/** The canvases of the page that hold graphics, and whether each is lost and is to be seen. */
const canvases = () => page.evaluate(() => [...document.querySelectorAll('canvas')].map((c) => {
  const gl = c.getContext('webgl2');
  const style = getComputedStyle(c);
  return { id: c.id || c.previousElementSibling?.id || '?', gl: !!gl, lost: !!gl?.isContextLost(), seen: style.visibility !== 'hidden' && style.display !== 'none' && Number(style.opacity) > 0 };
}));
const lose = () => page.evaluate(() => {
  for (const c of document.querySelectorAll('canvas')) c.getContext('webgl2')?.getExtension('WEBGL_lose_context')?.loseContext();
});

if (scenario === 'lost') {
  await page.waitForFunction(() => document.querySelector('#velody + canvas')?.getContext('webgl2'), null, { timeout: 20000 });
  assert.ok((await canvases()).some((c) => c.gl), 'the page has graphics of its own');
  await lose();
  await page.waitForFunction(() => [...document.querySelectorAll('canvas')].some((c) => c.getContext('webgl2')?.isContextLost()), null, { timeout: 5000 });
  await page.waitForTimeout(300);
  const seen = (await canvases()).filter((c) => c.lost && c.seen);
  assert.deepEqual(seen, [], 'a canvas that has lost its graphics is a white sheet over everything beneath it');
} else if (scenario === 'revive') {
  await page.waitForFunction(() => document.querySelector('#velody + canvas')?.getContext('webgl2'), null, { timeout: 20000 });
  await page.evaluate(() => { window.__first = true; });
  await lose();
  await page.waitForFunction(() => document.querySelector('#velody + canvas').getContext('webgl2').isContextLost());
  await page.evaluate(() => window.__tick(150000));
  await page.waitForFunction(() => window.__first === undefined && window.__stage?.letters, null, { timeout: 20000 });
  const [body] = await canvases().then((all) => all.filter((c) => c.gl));
  assert.ok(body && !body.lost, 'the page has her body again after two minutes');
} else if (scenario === 'leaving') {
  await say({ type: 'moment' }, { type: 'stream', id: 'q', state: 'start' });
  await say(cue('<cue id="lyric" layer="text" until="+0.1s" out="1" place="0.1 0.4 0.8 0.2"><p>줄 0</p></cue>'));
  await page.waitForFunction(() => [...__stage.cues.values()].some((c) => c.leaving != null), null, { timeout: 20000 });
  await say(cue('<cue id="lyric" layer="text" until="+60s" place="0.1 0.4 0.8 0.2"><p>줄 1</p></cue>'));
  await page.waitForFunction(() => [...__stage.cues.values()].some((c) => c.leaving == null && c.xml.includes('줄 1')), null, { timeout: 20000 });
  await page.waitForFunction(() => document.querySelectorAll('.cue').length === __stage.cues.size && __stage.cues.size === 1, null, { timeout: 4000 }).catch(() => {}); // it takes its fade, and then it is gone
  const [dom, held] = await page.evaluate(() => [document.querySelectorAll('.cue').length, __stage.cues.size]);
  assert.equal(dom, held, `the page shows ${dom} cues and the stage holds ${held}: what the stage lets go of is taken out of the page`);
  assert.equal(dom, 1);
} else {
  throw new Error(`no scenario ${scenario}`);
}
await close();
assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
console.log(`${scenario} holds`);
