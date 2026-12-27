// Conversation support in his hands: the small sign at the top that says whether she listens, the sheet behind it with the switch and what he can tell her about the place,
// and the records of what was said, while it is said and afterwards.
import { draw, el } from './cards.js';

export const day = new Intl.DateTimeFormat('ko-KR', { month: 'long', day: 'numeric', weekday: 'short' });
const hour = new Intl.DateTimeFormat('ko-KR', { hour: 'numeric', minute: '2-digit' });
export const at = (s) => hour.format(new Date(s * 1000));
const lasted = (r) => {
  const minutes = Math.round((r.last - r.began) / 60);
  return minutes < 1 ? '1분 미만' : minutes < 60 ? `${minutes}분` : `${Math.floor(minutes / 60)}시간${minutes % 60 ? ` ${minutes % 60}분` : ''}`;
};
const AT_ONCE = 60; // records that the server lists at once (support_store.py)
const LATE_MS = 100_000; // the account of a day is not there after this long: he may ask again
const summed = (title, s) => el('section', 'r-summary', el('h2', '', title), el('p', '', s.overview), s.points.length ? el('ul', '', s.points.map((p) => el('li', '', p))) : null,
  s.next.length ? [el('h3', '', '할 일'), el('ul', '', s.next.map((p) => el('li', '', p)))] : null,
  s.details.map((d) => [d.topic ? el('h3', '', d.topic) : null, el('p', '', d.text)]));

export const button = (cls, label, press) => {
  const b = Object.assign(el('button', cls, label), { type: 'button' });
  b.addEventListener('click', press);
  return b;
};

/** A line to write in. What stands in it goes to `done` when he presses enter. */
export const field = (hint, done, search = false) => {
  const input = Object.assign(el('input', 'r-field'), { placeholder: hint, autocomplete: 'off', enterKeyHint: search ? 'search' : 'send', maxLength: 200 });
  input.setAttribute('aria-label', hint);
  const form = el('form', '', input);
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    if (!search && !input.value.trim()) return;
    done(input.value.trim());
    input.blur();
    if (!search) input.value = '';
  });
  return form;
};

export class Records {
  constructor({ send }) {
    Object.assign(this, { send, now: { on: false, situations: {} }, sheet: document.getElementById('support'), sign: document.getElementById('sign'), shown: null, words: '' });
    this.sign.addEventListener('click', () => (this.isOpen ? this.close() : this.open()));
    this.sheet.addEventListener('click', (e) => e.target === this.sheet && this.close());
    this.panel = el('div', 'r-panel');
    this.sheet.append(this.panel);
    setInterval(() => this.isOpen && !document.hidden && this.follow(), 2000);
    this.signs();
  }

  get isOpen() {
    return !this.sheet.hidden;
  }

  /** How it stands, from the gateway. */
  state(now) {
    const was = this.now;
    this.now = now;
    this.asked = 0;
    this.signs();
    if (this.isOpen && !this.shown && JSON.stringify(was) !== JSON.stringify(now)) this.home();
  }

  signs() {
    const { on, listening, label } = this.now;
    this.sign.className = on ? (listening ? 'on' : 'on rests') : '';
    this.sign.replaceChildren(el('i'), el('span', '', on ? `${label || '대화 지원'} · ${listening ? '듣는 중' : '쉬는 중'}` : '대화 지원'));
    this.sign.setAttribute('aria-label', on ? '대화 지원이 켜져 있어요. 설정과 기록 열기' : '대화 지원 열기');
  }

  open(record = '') {
    this.sheet.hidden = false;
    if (record) this.read(record);
    else this.home();
  }

  close() {
    this.sheet.hidden = true;
    this.shown = null;
    this.panel.replaceChildren();
  }

  /** The back gesture: from a record to the list, from there to the stage. */
  back() {
    if (!this.isOpen) return false;
    if (this.shown) this.out();
    else this.close();
    return true;
  }

  turn(on) {
    this.send({ type: 'support', do: on ? 'on' : 'off' });
    const asked = (this.asked = performance.now());
    setTimeout(() => this.asked === asked && this.say('지금은 벨로디에 닿지 않아서 바꾸지 못했어요.'), 3500);
  }

  say(text) {
    const place = this.panel.querySelector('.r-news');
    if (place) place.textContent = text;
  }

  // ---------------------------------------------------------------- the first page

  home() {
    this.shown = null;
    const { on, listening, situations, situation, hint } = this.now;
    const turn = button(`r-switch${on ? ' on' : ''}`, el('i'), () => this.turn(!on));
    turn.setAttribute('role', 'switch');
    turn.setAttribute('aria-checked', String(on));
    turn.setAttribute('aria-label', '대화 지원');
    const about = !on ? '곁에서 오가는 말을 적어 두고, 도움이 될 것을 카드로 보여 드려요. 켜 두는 동안에는 아무 소리도 내지 않아요.'
      : listening ? '소리 없이 듣고 있어요. 모르는 것이 있으면 “이게 뭐야?”라고 말하거나 아래에 적어 주세요.'
        : '마이크가 꺼져 있어서 기록을 쉬고 있어요. 아래 마이크 버튼을 누르면 이어서 적어요.';
    this.list = el('div', 'r-list');
    this.panel.replaceChildren(...[
      el('header', 'r-head', el('h1', '', '대화 지원'), turn, button('r-x', '×', () => this.close())),
      el('p', 'r-about', about), el('p', 'r-news'),
      on && el('section', '', el('h2', '', '지금 어떤 자리인가요?'),
        el('div', 'r-chips', Object.entries(situations || {}).map(([key, name]) => {
          const chip = button(key === situation ? 'on' : '', name, () => this.send({ type: 'support', do: 'situation', value: key === situation ? '' : key }));
          chip.setAttribute('aria-pressed', String(key === situation));
          return chip;
        })),
        field(hint ? `알려 주신 말: ${hint}` : '예: 신제품 가격을 정하는 회의', (value) => this.send({ type: 'support', do: 'hint', value }))),
      on && el('section', '', el('h2', '', '물어보기'), field('적어 주시면 카드로 답해요', (value) => {
        this.send({ type: 'support', do: 'ask', value });
        this.close();
      })),
      el('section', 'r-records', el('h2', '', '기록'), field('기록에서 찾기', (value) => this.ask(value), true), this.list),
    ].filter(Boolean));
    const x = this.panel.querySelector('.r-x');
    x.setAttribute('aria-label', '닫기');
    this.panel.scrollTop = 0;
    this.ask(this.words);
  }

  ask(words) {
    this.words = words;
    this.older = false;
    this.send({ type: 'records', do: 'list', value: words });
  }

  row(r, from) {
    const running = r.id === this.now.record && this.now.on;
    const row = button('r-row', '', () => this.read(r.id, from));
    row.replaceChildren(el('b', '', r.title || r.first),
      el('small', '', [running ? '기록 중' : null, at(r.began), lasted(r), this.now.situations?.[r.situation], `${r.said}마디`].filter(Boolean).join(' · ')));
    row.classList.toggle('on', !!running);
    return row;
  }

  /** The records under the days they began in; a day opens its own page. */
  rows(records) {
    if (!records.length) return [el('p', 'r-none', this.words ? '그 말이 나온 기록이 없어요.' : '아직 기록이 없어요.')];
    let last = '';
    return records.flatMap((r) => {
      const date = day.format(new Date(r.began * 1000));
      const head = [];
      if (date !== last) {
        const open = button('r-day', el('span', '', date), () => this.openDay(new Date(r.began * 1000).setHours(0, 0, 0, 0) / 1000));
        open.append(el('small', '', '하루 요약 ›'));
        head.push(el('h3', '', open));
      }
      last = date;
      return [...head, this.row(r)];
    });
  }

  // ---------------------------------------------------------------- one day

  /** What happened on the day that begins at `since`, midnight here, and the records it happened in. */
  openDay(since) {
    this.shown = { day: String(since) };
    this.panel.replaceChildren(el('header', 'r-head', this.leave(), el('h1', '', day.format(new Date(since * 1000)))), el('p', 'r-none', '불러오는 중이에요.'));
    this.askDay();
  }

  askDay() {
    this.send({ type: 'records', do: 'day', value: this.shown.day });
  }

  /** Has the account of the day written. The server keeps it, and it is asked for until it is there. */
  sumDay() {
    const { shown } = this;
    Object.assign(shown, { asked: performance.now(), made: shown.got.summary?.at });
    this.send({ type: 'support', do: 'day', value: shown.day });
  }

  takeDay(m) {
    const { shown } = this;
    if (shown?.day !== m.value) return;
    const first = !shown.got;
    shown.got = m;
    if (first && m.stale) this.sumDay(); // it is written when he looks, not before
    else if (shown.asked && m.summary?.at !== shown.made) shown.asked = 0;
    const late = shown.asked > 0 && performance.now() - shown.asked > LATE_MS;
    const drawn = JSON.stringify([m.records, m.summary, m.stale, !!shown.asked, late]);
    if (drawn === shown.drawn) return;
    shown.drawn = drawn;
    const { scrollTop } = this.panel;
    this.dayPage(shown, late);
    this.panel.scrollTop = first ? 0 : scrollTop;
  }

  dayPage({ day: since, got, asked }, late) {
    const { records, summary, stale, worth } = got;
    const writing = asked && !late;
    this.panel.replaceChildren(...[
      el('header', 'r-head', this.leave(), el('h1', '', day.format(new Date(since * 1000)))),
      el('p', 'r-about', records.length ? `기록 ${records.length}개 · ${records.reduce((n, r) => n + r.said, 0)}마디` : '그날의 기록이 없어요.'),
      summary && summed('하루 요약', summary),
      !summary && !worth && records.length > 0 && el('p', 'r-none', '하루를 요약할 만큼 오간 말이 없어요.'),
      writing && el('p', 'r-none', '요약하는 중이에요.'),
      late && el('p', 'r-none', '아직 요약하지 못했어요.'),
      stale && !writing && button('r-wide', summary ? '새로 나눈 말까지 다시 요약' : '다시 요약', (e) => {
        e.target.disabled = true;
        this.sumDay();
      }),
      records.length > 0 && el('section', 'r-records', el('h2', '', '있었던 일'), records.map((r) => this.row(r, since))),
    ].filter(Boolean));
  }

  // ---------------------------------------------------------------- one record

  /** `from`: the day he came from, where "back" leads. */
  read(id, from) {
    this.shown = { id, from, after: 0, lines: [] };
    this.panel.replaceChildren(el('header', 'r-head', this.leave(), el('h1', '', '기록')), el('p', 'r-none', '불러오는 중이에요.'));
    this.send({ type: 'records', do: 'open', value: id });
  }

  leave() {
    const b = button('r-x r-back', '‹', () => this.out());
    b.setAttribute('aria-label', this.shown?.from ? '그날의 요약으로' : '기록 목록으로');
    return b;
  }

  /** One step back: from a record to its day if he came from there, else to the list. */
  out() {
    const from = this.shown?.from;
    if (from) this.openDay(from);
    else this.home();
  }

  /** While it goes on, what is said now comes in as well; and the account of a day, when it has been written. */
  follow() {
    const { shown } = this;
    if (shown?.asked) this.askDay();
    else if (shown?.id && shown.id === this.now.record && this.now.on) this.send({ type: 'records', do: 'open', value: shown.id, after: shown.after });
  }

  /** What the server has found. */
  take(m) {
    if (!this.isOpen) return;
    if (m.type === 'day') return this.takeDay(m);
    if (m.do === 'list') return this.takeList(m);
    if (this.shown?.id !== m.value) return;
    if (m.do === 'forget') return this.out();
    if (!m.record) return this.panel.lastElementChild.replaceWith(el('p', 'r-none', '이 기록은 지워졌어요.'));
    const { shown } = this;
    const first = !shown.record;
    const drawn = JSON.stringify([m.record.cards, m.record.summary]);
    if (!first && !m.record.lines.length && drawn === shown.drawn) return;
    shown.lines.push(...m.record.lines.filter((line) => line.id > shown.after));
    shown.after = shown.lines.at(-1)?.id || 0;
    Object.assign(shown, { record: m.record, drawn });
    const atEnd = this.panel.scrollHeight - this.panel.scrollTop - this.panel.clientHeight < 60;
    const { scrollTop } = this.panel;
    this.page(shown);
    this.panel.scrollTop = first ? 0 : atEnd ? this.panel.scrollHeight : scrollTop;
  }

  takeList(m) {
    if (this.shown || m.value !== this.words || !this.list) return;
    this.found = this.older ? [...this.found, ...m.records] : m.records;
    this.older = false;
    const more = m.records.length === AT_ONCE && button('r-wide', '이전 기록 더 보기', () => {
      more.disabled = true;
      this.older = true;
      this.send({ type: 'records', do: 'list', value: this.words, before: this.found.at(-1).last });
    });
    this.list.replaceChildren(...[this.rows(this.found), more].flat().filter(Boolean));
  }

  page({ record: r, lines }) {
    const running = r.id === this.now.record && this.now.on;
    const s = r.summary;
    const events = [...lines.map((line) => ({ at: line.at, line })), ...r.cards.map((card) => ({ at: card.at, card }))].sort((a, b) => a.at - b.at);
    let minute = '';
    const said = events.map(({ at: when, line, card }) => {
      const now = at(when);
      const time = now === minute ? null : el('time', '', now);
      minute = now;
      return el('div', `r-line${line ? ` r-${line.kind}` : ''}`, time, line ? el('p', '', line.text) : draw({ kind: card.kind, form: card.form || { form: 'word', title: card.title, text: card.text } }));
    });
    this.panel.replaceChildren(...[
      el('header', 'r-head', this.leave(), el('h1', '', r.title || '기록')),
      el('p', 'r-about', [day.format(new Date(r.began * 1000)), `${at(r.began)}부터 ${lasted(r)}`, this.now.situations?.[r.situation], running ? '기록 중' : null].filter(Boolean).join(' · ')),
      s && summed('요약', s),
      running && button('r-wide', s ? '지금까지 다시 요약' : '지금까지 요약', (e) => {
        e.target.disabled = true;
        e.target.textContent = '요약하는 중이에요';
        this.send({ type: 'support', do: 'summary' });
      }),
      el('section', 'r-said', el('h2', '', '오간 말'), said),
      !running && this.forget(r.id),
    ].flat().filter(Boolean));
  }

  /** Gone is gone: it takes a second touch. */
  forget(id) {
    const b = button('r-wide r-forget', '이 기록 지우기', () => {
      if (b.classList.contains('sure')) return this.send({ type: 'records', do: 'forget', value: id });
      b.classList.add('sure');
      b.textContent = '한 번 더 누르면 지워져요';
      setTimeout(() => {
        b.classList.remove('sure');
        b.textContent = '이 기록 지우기';
      }, 4000);
    });
    return b;
  }
}
