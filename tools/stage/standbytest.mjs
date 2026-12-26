// The phone's settings own the switch only after the page and the app have agreed. Exercise both generations on the actual page.
import assert from 'node:assert/strict';
import { open } from './page.mjs';

const { page, close, said } = await open({ w: 475, h: 751, init: () => {
  window.messages = [];
  window.velodyNative = { postMessage: (raw) => messages.push(JSON.parse(raw)) };
  window.WebSocket = class {
    readyState = 1;
    send(raw) { if (JSON.parse(raw).type === 'onair') messages.push({ type: 'switch', on: JSON.parse(raw).on }); }
  };
} });
const air = page.locator('#onair'), sign = page.locator('#sign');
const last = (type) => page.evaluate((t) => messages.findLast((m) => m.type === t), type);
const resting = (idle) => page.waitForFunction((v) => messages.findLast((m) => m.type === 'standby')?.idle === v, idle, { timeout: 5000 });
try {
  await page.waitForFunction(() => messages.some((m) => m.type === 'ready'));
  await air.click();
  assert.equal((await last('switch')).on, true, 'an older app still has a switch');
  await air.click();
  assert.equal((await last('switch')).on, false);
  await page.evaluate(() => velody.standby());
  assert.equal((await last('standby')).idle, true);
  assert.equal((await last('broadcast')).enabled, false);
  await page.evaluate(() => { messages.splice(0, messages.length, ...messages.filter((m) => m.type === 'switch')); velody.standby(); });
  await resting(true);
  assert.equal(await air.isVisible(), false);
  await page.evaluate(() => { velody.broadcast('true'); velody.receive({ type: 'broadcast', on: true }); });
  assert.equal((await last('broadcast')).enabled, false);
  await page.evaluate(() => { velody.broadcast(true); velody.broadcast(true); });
  assert.equal(await air.innerText(), '송출 대기 · 종료');
  assert.equal((await last('onair')).on, false, 'no sound rerouted without a viewer');
  await page.evaluate(() => __stage.handle({ type: 'watched', on: true }));
  assert.equal(await air.innerText(), '송출 중 · 종료');
  assert.equal((await last('onair')).on, true);
  await page.evaluate(() => velody.dimControls(true));
  await page.waitForFunction(() => getComputedStyle(document.querySelector('#sign')).opacity === '0');
  const hidden = await sign.boundingBox();
  await page.mouse.click(hidden.x + hidden.width / 2, hidden.y + hidden.height / 2);
  assert.equal(await page.locator('#support').isVisible(), false, 'a hidden sign took the touch');
  await page.evaluate(() => __stage.handle({ type: 'support', state: { on: true, listening: true } }));
  for (const [width, height] of [[475, 751], [751, 475], [821, 1088], [1088, 821]]) {
    await page.setViewportSize({ width, height });
    const [a, b] = await Promise.all([sign.boundingBox(), air.boundingBox()]);
    assert.ok(a.x + a.width < b.x && b.x + b.width <= width && Math.min(a.y, b.y) >= 44, `signs collide at ${width}`);
    for (const button of [sign, air]) assert.ok(await button.evaluate((e) => {
      const r = e.getBoundingClientRect();
      return getComputedStyle(e).opacity === '1' && e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
    }), 'an active sign vanished or cannot be pressed');
  }
  await air.click();
  assert.equal(await air.isVisible(), false);
  assert.equal((await last('onair')).on, false);
  assert.deepEqual(await page.evaluate(() => messages.filter((m) => m.type === 'switch').map((m) => m.on)), [true, false, true, false]);
  await page.evaluate(() => { __stage.handle({ type: 'support', state: { on: false } }); velody.dimControls(false); });
  await sign.click();
  await resting(false);
  await page.getByRole('button', { name: '닫기', exact: true }).click();
  await resting(true);
  await page.evaluate(() => velody.receive({ type: 'question', id: 'sample', text: '지금 열까요?', buttons: [] }));
  await resting(false);
  await page.evaluate(() => velody.receive({ type: 'question', done: true, id: 'sample' }));
  await resting(true);
  await page.evaluate(() => velody.receive({ type: 'music', id: 'test', position: 200, playing: false, title: 'Test' }));
  await resting(false);
  await page.evaluate(() => velody.receive({ type: 'music', id: '', position: 0, playing: false }));
  await resting(true);
  assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
} finally {
  await close();
}
