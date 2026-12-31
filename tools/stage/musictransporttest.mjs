// The song's player while the app dims the controls: a touch that brings them back presses nothing, and a later touch on the
// toggle pauses the song. Real pointer events on the real page; the fake app applies what the page asks of its player.
import assert from 'node:assert/strict';
import { open } from './page.mjs';

const { page, feed, close, said } = await open({
  w: 475,
  h: 751,
  init: () => {
    window.messages = [];
    window.velodyNative = {
      postMessage(raw) {
        const m = JSON.parse(raw);
        messages.push(m);
        if (m.type === 'music' && m.action === 'pause' && window.player) player.to(player.now(), false);
        if (m.type === 'music' && m.action === 'resume' && window.player) player.to(player.now(), true);
      },
    };
    window.WebSocket = class {
      constructor() { this.readyState = 1; }
      send() {}
      close() {}
    };
  },
});

const actions = () => page.evaluate(() => messages.filter((m) => m.type === 'music' || m.type === 'selectTrack').map((m) => m.action ?? m.type));
const clear = () => page.evaluate(() => messages.splice(0));
const lastStandby = () => page.evaluate(() => messages.findLast((m) => m.type === 'standby'));
const centre = async (selector) => {
  const b = await page.locator(selector).boundingBox();
  assert.ok(b, `${selector} has no box`);
  return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
};
const playerHidden = () => page.waitForFunction(() => {
  const p = document.querySelector('#player');
  return p.inert && getComputedStyle(p).opacity === '0';
}, null, { timeout: 3000 });
const playerShown = () => page.waitForFunction(() => {
  const p = document.querySelector('#player');
  return !p.inert && getComputedStyle(p).opacity === '1';
}, null, { timeout: 3000 });

try {
  await feed([], { id: 'song-1' });
  await page.evaluate(() => { player.to(100, true); velody.standby(); });
  await page.waitForFunction(() => messages.findLast((m) => m.type === 'standby')?.song === true);
  assert.equal((await lastStandby()).idle, false);
  await page.waitForFunction(() => document.querySelector('[data-play="toggle"]').getAttribute('aria-label') === 'Pause');

  await page.evaluate(() => velody.dimControls(true));
  await playerHidden();

  // Full taps at each hidden control and on the empty stage send nothing and change nothing.
  await clear();
  for (const selector of ['[data-play="toggle"]', '[data-play="next"]', '[data-play="previous"]', '[data-play="stop"]']) {
    const p = await centre(selector);
    await page.mouse.click(p.x, p.y);
  }
  await page.mouse.click(20, 200);
  await page.waitForTimeout(150);
  assert.deepEqual(await actions(), [], 'a touch that woke the hidden player sent a music action');
  assert.equal(await page.evaluate(() => player.playing), true, 'a touch that woke the hidden player changed playback');

  // Reveal between pointer down and up: the gesture was a waking one and stays so.
  const toggle = await centre('[data-play="toggle"]');
  await page.mouse.move(toggle.x, toggle.y);
  await page.mouse.down();
  await page.evaluate(() => velody.dimControls(false));
  await page.mouse.up();
  await page.waitForTimeout(150);
  assert.deepEqual(await actions(), [], 'a reveal between down and up sent a music action');

  // Reveal just before the touch: still within the wake window.
  await page.evaluate(() => velody.dimControls(true));
  await playerHidden();
  await page.evaluate(() => velody.dimControls(false));
  await page.mouse.click(toggle.x, toggle.y);
  await page.waitForTimeout(150);
  assert.deepEqual(await actions(), [], 'a touch just after the reveal sent a music action');

  // A touch later than the wake window pauses.
  await page.waitForTimeout(400);
  await page.mouse.click(toggle.x, toggle.y);
  await page.waitForTimeout(150);
  assert.ok((await actions()).includes('pause'), 'a later touch on the toggle did not pause');
  assert.equal(await page.evaluate(() => player.playing), false);

  // A question on the screen: the song no longer asks for the screen, and the player is visible again.
  await page.evaluate(() => velody.dimControls(true));
  await clear();
  await page.evaluate(() => velody.receive({ type: 'question', id: 'q-test', text: 'Which?', buttons: [{ label: 'Yes', answer: 'yes' }] }));
  await page.waitForFunction(() => messages.findLast((m) => m.type === 'standby')?.song === false);
  assert.equal((await lastStandby()).idle, false);
  await playerShown();
  await page.evaluate(() => velody.receive({ type: 'question', done: true, id: 'q-test' }));

  // The pill of open decisions stands for days: it keeps the song's player from nothing, and works with one touch while the player is hidden.
  await page.evaluate(() => __stage.handle({ type: 'queue', jobs: [{ id: 'dev-inbox', s: 'ask', t: 'Decisions: 1', do: 'dev_list' }] }));
  await page.waitForFunction(() => messages.findLast((m) => m.type === 'standby')?.song === true);
  await page.evaluate(() => velody.dimControls(true));
  await playerHidden();
  await page.evaluate(() => document.querySelector('#queue button').addEventListener('click', () => { window.pressed = true; }));
  const pill = await centre('#queue button');
  await page.mouse.click(pill.x, pill.y);
  assert.equal(await page.evaluate(() => window.pressed), true, 'the pill that stays on the screen lost its first touch');

  assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
  console.log('MUSIC TRANSPORT TEST OK');
} finally {
  await close();
}
