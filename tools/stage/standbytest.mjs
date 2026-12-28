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
const air = page.locator('#onair'), sign = page.locator('#sign'), kept = page.locator('#kept');
const last = (type) => page.evaluate((t) => messages.findLast((m) => m.type === t), type);
const resting = (idle) => page.waitForFunction((v) => messages.findLast((m) => m.type === 'standby')?.idle === v, idle, { timeout: 5000 });
const listening = () => page.evaluate(() => __stage.handle({ type: 'support', state: { on: true, listening: true } }));
const pressable = (button) => button.evaluate((e) => {
  const r = e.getBoundingClientRect();
  return r.width >= 44 && r.height >= 40 && getComputedStyle(e).opacity === '1' && e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
});
async function menu(label, dimmed = false) {
  const buttons = dimmed ? [sign, air] : [sign, air, kept];
  for (const [width, height] of [[320, 640], [475, 751], [751, 475], [821, 1088], [1088, 821]]) {
    await page.setViewportSize({ width, height });
    const where = `${label} at ${width}×${height}`;
    const [a, b, c] = await Promise.all(buttons.map((button) => button.boundingBox()));
    assert.ok(a.x >= 0 && a.x + a.width < b.x && b.x + b.width <= width && Math.min(a.y, b.y) >= 44, `signs collide: ${where}`);
    if (!dimmed) assert.ok(b.x + b.width < c.x && c.x + c.width <= width && c.y === b.y, `archive misplaced: ${where}`);
    assert.equal(await air.innerText(), width === 320 ? label.replace(' to cast', '') : label, where);
    assert.equal(await air.getAttribute('aria-label'), label, where);
    assert.match(await sign.innerText(), /Listening/, where);
    assert.equal(await sign.getAttribute('aria-label'), 'Conversation support is on. Open settings and history', where);
    assert.ok(await page.locator('#sign span, #onair span').evaluateAll((spans) => spans.every((s) => s.scrollWidth <= s.clientWidth)), `label clipped: ${where}`);
    for (const button of buttons) assert.ok(await pressable(button), `an active sign vanished or cannot be pressed: ${where}`);
  }
}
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
  assert.equal(await air.innerText(), 'Waiting to cast · Stop');
  assert.equal((await last('onair')).on, false, 'no sound rerouted without a viewer');
  await listening();
  await menu('Waiting to cast · Stop');
  await page.setViewportSize({ width: 475, height: 751 });
  await page.evaluate(() => __stage.handle({ type: 'support', state: { on: false } }));
  await page.evaluate(() => __stage.handle({ type: 'watched', on: true }));
  assert.equal(await air.innerText(), 'Casting · Stop');
  assert.equal((await last('onair')).on, true);
  await page.evaluate(() => velody.dimControls(true));
  await page.waitForFunction(() => getComputedStyle(document.querySelector('#sign')).opacity === '0');
  const hidden = await sign.boundingBox();
  await page.mouse.click(hidden.x + hidden.width / 2, hidden.y + hidden.height / 2);
  assert.equal(await page.locator('#support').isVisible(), false, 'a hidden sign took the touch');
  await listening();
  await menu('Casting · Stop', true);
  await page.evaluate(() => velody.dimControls(false));
  await menu('Casting · Stop');
  await page.evaluate(() => velody.dimControls(true));
  await air.click();
  assert.equal(await air.isVisible(), false);
  assert.equal((await last('onair')).on, false);
  assert.deepEqual(await page.evaluate(() => messages.filter((m) => m.type === 'switch').map((m) => m.on)), [true, false, true, false]);
  await page.evaluate(() => { __stage.handle({ type: 'support', state: { on: false } }); velody.dimControls(false); });
  await sign.click();
  await resting(false);
  await page.setViewportSize({ width: 320, height: 640 });
  const title = page.getByRole('heading', { name: 'Conversation support', exact: true });
  const turn = page.getByRole('switch', { name: 'Conversation support', exact: true });
  const exit = page.getByRole('button', { name: 'Close', exact: true });
  const [h, t, x] = await Promise.all([title.boundingBox(), turn.boundingBox(), exit.boundingBox()]);
  assert.ok(h.x >= 0 && h.x + h.width < t.x && t.x + t.width < x.x && x.x + x.width <= 320, 'support header crowded out a control');
  assert.ok(await pressable(turn) && await pressable(exit), 'support switch or close cannot be pressed');
  await exit.click();
  await page.setViewportSize({ width: 1088, height: 821 });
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
