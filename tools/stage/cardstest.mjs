// Every form of card of conversation support, laid on the real page: it lies whole inside the screen, on none of the signs above it, and the values of a table begin at one line.
//   node tools/stage/cardstest.mjs [web folder]
import assert from 'node:assert/strict';
import { open } from './page.mjs';

const { page, close, said } = await open({ w: 475, h: 751, ...(process.argv[2] ? { web: process.argv[2] } : {}) });
const TEXT = '찾아서 확인한 설명이에요. 한 줄보다 길어서 줄이 바뀌어도 카드는 화면 안에 있어야 해요.';
const FORMS = {
  word: { form: 'word', title: '래그', text: TEXT },
  facts: { form: 'facts', title: '삼성전자', text: '', facts: [['이름', '삼성전자'], ['설립 연도', '1969년 1월 13일'], ['창립 이후 누적 매출액', '약 3천조 원'], ['본사', '경기도 수원시 영통구']] },
  photo: { form: 'photo', title: '이순신', text: TEXT, photos: [], facts: [['출생', '1545년'], ['직위', '삼도수군통제사'], ['대표적인 해전', '한산도 대첩']] },
  number: { form: 'number', title: '식비', text: TEXT, number: '300,000', unit: '원' },
  list: { form: 'list', title: '준비물', text: '', items: ['물', '모자', '여분의 양말', '손난로와 보조 배터리'] },
  compare: { form: 'compare', title: '비교', sides: [{ name: '앞', points: ['빠르다', '비싸다'] }, { name: '뒤', points: ['느리다', '싸다'] }] },
  scripture: { form: 'scripture', title: '로마서 8:28', text: '', verses: [['28', '우리가 알거니와 하나님을 사랑하는 자 곧 그의 뜻대로 부르심을 입은 자들에게는 모든 것이 합력하여 선을 이루느니라']] },
  note: { form: 'note', title: '대화 지원 중이에요', text: TEXT, buttons: [{ label: '끄고 하기', do: 'off', value: '' }, { label: '괜찮아요', do: 'leave', value: '' }] },
  decisions: { form: 'note', title: '결정할 작업', text: '', rows: true, buttons: [{ label: '달력 읽기', do: 'dev_ask', value: 'a' }, { label: '메일 읽기', do: 'dev_ask', value: 'b' }] },
};
const SIZES = [[475, 751], [751, 475], [821, 1088]];
const lay = (id, form) => page.evaluate(([id, form]) => {
  __stage.handle({ type: 'card', id, kind: 'answer', asked: true, form, pending: false, life: 600, age: 0 });
  document.getAnimations().forEach((a) => a.finish());
}, [id, form]);
const gone = (id) => page.evaluate((id) => __stage.handle({ type: 'card', id, gone: true }), id);
const box = (selector) => page.evaluate((s) => [...document.querySelectorAll(s)].map((e) => {
  const r = e.getBoundingClientRect();
  return { x: r.x, y: r.y, w: r.width, h: r.height, shown: getComputedStyle(e).visibility !== 'hidden' && r.width > 0 };
}), selector);
const apart = (a, b) => a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;

try {
  const labels = await page.evaluate(async () => {
    const { day, at } = await import('./records.js');
    const afternoon = new Date(2026, 11, 28, 12, 5);
    return `${day.format(afternoon)} ${at(afternoon.getTime() / 1000)}`;
  });
  assert.doesNotMatch(labels, /\p{Script=Hangul}/u);
  assert.match(labels, /^Mon, December 28 12:05\sPM$/);

  await page.evaluate(() => __stage.handle({ type: 'support', state: { on: true, listening: true } }));
  for (const [width, height] of SIZES) {
    await page.setViewportSize({ width, height });
    for (const [name, form] of Object.entries(FORMS)) {
      await lay(name, form);
      if (form.rows) assert.deepEqual(await page.locator('#cards .k-rows button').allTextContents(), ['달력 읽기', '메일 읽기']);
      const [card] = await box(`#cards .k-card`);
      const where = `${name} at ${width}x${height}`;
      assert.ok(card, `no card for ${where}`);
      assert.ok(card.x >= 0 && card.x + card.w <= width && card.y >= 0 && card.y + card.h <= height, `${where}: the card is not whole on the screen ${JSON.stringify(card)}`);
      for (const sign of await box('#sign, #onair')) if (sign.shown) assert.ok(apart(card, sign), `${where}: the card lies on a sign ${JSON.stringify([card, sign])}`);
      if (form.facts) {
        const starts = await page.evaluate(() => [...document.querySelectorAll('#cards .k-facts dd')].map((e) => Math.round(e.getBoundingClientRect().x * 10) / 10));
        assert.equal(new Set(starts).size, 1, `${where}: the values of the table begin at ${starts}`);
        assert.equal(starts.length, form.facts.length);
      }
      await gone(name);
      await page.evaluate(() => document.querySelectorAll('#cards .k-card').forEach((e) => e.remove()));
    }
  }
  assert.deepEqual(said.filter((m) => m.startsWith('PAGE ERROR')), []);
} finally {
  await close();
}
