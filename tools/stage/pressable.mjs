// Every button that is to be seen can be pressed: whole on the screen, and nothing lies over it. In all that the page may show at once, on the screens he has.
//   node tools/stage/pressable.mjs [web folder]
// No button is named here: what is added to the page is looked at as well.
import assert from 'node:assert/strict';
import { open } from './page.mjs';

const { page, close, said } = await open({ w: 475, h: 751, init: () => {
  window.velodyNative = { postMessage: () => {} };
  window.WebSocket = class {
    readyState = 1;
    send() {}
  };
}, ...(process.argv[2] ? { web: process.argv[2] } : {}) });
const SIZES = [[475, 751], [751, 475], [821, 1088], [1088, 821], [1920, 1080]];
const JOBS = [{ s: 'ask', t: 'Decisions: 6', do: 'decide' }, { s: 'run', t: '노트북 가격 알아보기', p: true }, { s: 'wait', t: '회의 자료 정리하기' }, { s: 'wait', t: '여행 일정 알아보기' }, { s: 'wait', t: '주말에 갈 만한 식당 찾아보기' }, { s: 'wait', t: '지난달 회의에서 나온 숙제 모으기' },
  { s: 'wait', t: '새 노트북과 쓰던 노트북 견주기' }, { s: 'wait', t: '발표 자료의 숫자 다시 확인하기' }]; // more than any screen has room for
const CARD = { type: 'card', id: 'c', kind: 'answer', asked: true, pending: false, life: 600, age: 0,
  form: { form: 'note', title: '대화 지원 중이에요', text: '이대로 이어서 들을까요?', buttons: [{ label: '끄고 하기', do: 'off', value: '' }, { label: '괜찮아요', do: 'leave', value: '' }] } };
const SHOWN = { // what may be there beside anything else: how it comes, and how it goes
  support: [() => __stage.handle({ type: 'support', state: { on: true, listening: true } }), () => __stage.handle({ type: 'support', state: { on: false } })],
  jobs: [(jobs) => __stage.handle({ type: 'queue', jobs }), () => __stage.handle({ type: 'queue', jobs: [] })],
  onair: [() => { velody.receive({ type: 'broadcast', on: true }); velody.broadcast(true); }, () => velody.broadcast(false)],
  card: [(_, card) => __stage.handle(card), () => { __stage.handle({ type: 'card', id: 'c', gone: true }); document.querySelectorAll('#cards .k-card').forEach((e) => e.remove()); }],
  question: [() => velody.receive({ type: 'question', id: 'q', text: '내일 오후 세 시 회의를 네 시로 옮길까요?', buttons: ['네, 옮겨 주세요', '아니요'] }), () => velody.receive({ type: 'question', done: true, id: 'q' })],
  song: [() => velody.receive({ type: 'music', id: 'one', position: 200, playing: false, title: '노래 제목', artist: '가수', previous: true, next: true }), () => velody.receive({ type: 'music', id: '', position: 0, playing: false })],
};
const names = Object.keys(SHOWN);
const SETS = [[], ...names.map((n) => [n]), ...names.flatMap((a, i) => names.slice(i + 1).map((b) => [a, b])), names];

/** Runs in the page: what is wrong with the buttons that are to be seen. */
const look = () => {
  document.getAnimations().forEach((a) => { try { a.finish(); } catch { /* one that never ends */ } });
  const wrong = [];
  let n = 0;
  for (const b of document.querySelectorAll('button, [role=button], .q-pill')) {
    let clear = 1;
    for (let e = b; e; e = e.parentElement) clear *= Number(getComputedStyle(e).opacity);
    const r = b.getBoundingClientRect(), css = getComputedStyle(b);
    if (!r.width || !r.height || css.visibility !== 'visible' || clear < 0.2 || b.disabled || b.closest('[inert]')) continue;
    n++;
    const name = b.id || b.className || b.getAttribute('aria-label') || b.textContent.trim();
    if (b.closest('#question')?.scrollHeight > b.closest('#question')?.clientHeight + 1) continue; // it is scrolled
    if (r.x < -1 || r.right > innerWidth + 1 || r.y < -1 || r.bottom > innerHeight + 1) wrong.push(`${name} is not whole on the screen`);
    const points = [[0.5, 0.5], [0, 0.5], [1, 0.5], [0.5, 0], [0.5, 1]].map(([x, y]) => [r.x + 3 + x * (r.width - 6), r.y + 3 + y * (r.height - 6)]); // its middle and its four sides
    const told = css.pointerEvents === 'none' && !b.matches('button'); // a sign that is only read: made touchable for the look
    if (told) b.style.pointerEvents = 'auto';
    const there = points.map(([x, y]) => document.elementFromPoint(x, y)).find((e) => !b.contains(e) && !(e?.contains(b) && e !== document.body));
    if (told) b.style.pointerEvents = '';
    if (there && !there.closest('#question')) wrong.push(`${name} is under ${there.id || there.className.baseVal || there.className || there.tagName}`); // a question comes first
  }
  return [n, wrong];
};
const found = new Set();
let most = 0;
try {
  await page.evaluate(() => { velody.standby(); velody.standby(); velody.broadcast(false); }); // an app of today: the sign of a broadcast is there only while there is one
  assert.equal(await page.locator('#onair').isVisible(), false);
  for (const set of SETS) {
    for (const n of set) await page.evaluate(([f, jobs, card]) => (0, eval)(f)(jobs, card), [`(${SHOWN[n][0]})`, JOBS, CARD]);
    for (const [width, height] of SIZES) {
      await page.setViewportSize({ width, height });
      await page.evaluate(() => new Promise((ok) => requestAnimationFrame(() => requestAnimationFrame(ok))));
      const [n, wrong] = await page.evaluate(look);
      most = Math.max(most, n);
      for (const w of wrong) found.add(`${w} at ${width}x${height} with ${set.join(', ') || 'nothing else'}`);
    }
    for (const n of set) await page.evaluate((f) => (0, eval)(f)(), `(${SHOWN[n][1]})`);
  }
  console.log(`${SETS.length} screens of ${SIZES.length} sizes, up to ${most} buttons`);
  assert.ok(most >= 8, `only ${most} buttons were seen: nothing has been proven`);
  assert.deepEqual([...found], []);
  assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
} finally {
  await close();
}
