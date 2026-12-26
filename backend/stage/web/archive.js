// His archive in his hands: the work he has handed over and what he and she have said, to read and to search. The sign in the top corner counts the work that has
// come to an end since he last opened it.
import { el } from './cards.js';
import { at, button, day, field } from './records.js';

const KINDS = { tasks: '맡긴 일', talks: '대화' };
const STATES = { working: '하는 중', done: '끝남', failed: '못 끝냄', stopped: '멈춤' };
const NO_RESULT = { working: '아직 하는 중이에요.', done: '결과는 남기지 않았어요. 메일, 일정, 파일을 읽은 일은 부탁만 남아요.', failed: '남은 결과가 없어요.', stopped: '남은 결과가 없어요.' };
const COUNT_EVERY_MS = 15000;
const dated = (s) => `${day.format(new Date(s * 1000))} ${at(s)}`;

export class Archive {
  constructor({ send }) {
    Object.assign(this, { send, kind: 'tasks', words: '', found: null, since: Infinity, fresh: 0, sign: document.getElementById('kept'), sheet: document.getElementById('archive') });
    this.sign.addEventListener('click', () => this.open());
    this.sheet.addEventListener('click', (e) => e.target === this.sheet && this.close());
    this.panel = el('div', 'r-panel');
    this.sheet.append(this.panel);
    setInterval(() => !document.hidden && this.send({ type: 'archive', do: 'count' }), COUNT_EVERY_MS);
  }

  get isOpen() {
    return !this.sheet.hidden;
  }

  open() {
    this.sheet.hidden = false;
    Object.assign(this, { kind: 'tasks', words: '', found: null, since: Infinity });
    this.home();
    this.ask('show');
  }

  close() {
    this.sheet.hidden = true;
    this.reading = null;
    this.panel.replaceChildren();
  }

  /** The back gesture: from one entry to the list, from there to the stage. */
  back() {
    if (!this.isOpen) return false;
    if (this.reading) this.home();
    else this.close();
    return true;
  }

  badge(fresh) {
    this.fresh = fresh;
    this.sign.classList.toggle('new', fresh > 0);
    this.sign.querySelector('b').textContent = fresh ? (fresh > 99 ? '99+' : String(fresh)) : '';
    this.sign.setAttribute('aria-label', fresh ? `보관함 열기, 새로 보관된 것 ${fresh}개` : '보관함 열기');
  }

  /** `show` is the opening of the archive: from then on he has seen what is in it. `list` is a search. */
  ask(what) {
    this.send({ type: 'archive', do: what, value: this.words });
    clearTimeout(this.waiting);
    this.waiting = setTimeout(() => this.list?.replaceChildren(el('p', 'r-none', '지금은 벨로디에 닿지 않아요. 다시 열어 주세요.')), 5000);
  }

  /** What the server has found. */
  take(m) {
    this.badge(m.fresh);
    if (m.do === 'count' || !this.isOpen || m.value !== this.words) return;
    clearTimeout(this.waiting);
    if (m.do === 'show') this.since = m.since;
    this.found = { tasks: m.tasks, talks: m.talks };
    if (!this.reading) this.rows();
  }

  home() {
    this.reading = null;
    const x = button('r-x', '×', () => this.close());
    x.setAttribute('aria-label', '닫기');
    const search = field('보관함에서 찾기', (words) => {
      this.words = words;
      this.found = null;
      this.rows();
      this.ask('list');
    }, true);
    search.firstChild.value = this.words;
    this.chips = el('div', 'r-chips', Object.keys(KINDS).map((kind) => button('', KINDS[kind], () => {
      this.kind = kind;
      this.rows();
      this.panel.scrollTop = 0;
    })));
    this.list = el('div', 'r-list');
    this.panel.replaceChildren(el('header', 'r-head', el('h1', '', '보관함'), x), search, this.chips, this.list);
    this.panel.scrollTop = 0;
    this.rows();
  }

  rows() {
    Object.keys(KINDS).forEach((kind, i) => {
      const chip = this.chips.children[i];
      chip.className = kind === this.kind ? 'on' : '';
      chip.setAttribute('aria-pressed', String(kind === this.kind));
      chip.textContent = this.words && this.found ? `${KINDS[kind]} ${this.found[kind].length}` : KINDS[kind];
    });
    const entries = this.found?.[this.kind];
    if (!entries?.length) {
      const none = !entries ? '불러오는 중이에요.' : this.words ? '그 말이 들어 있는 것이 없어요.' : `아직 보관된 ${KINDS[this.kind]}이 없어요.`;
      return this.list.replaceChildren(el('p', 'r-none', none));
    }
    let last = '';
    this.list.replaceChildren(...entries.flatMap((entry) => {
      const date = day.format(new Date(entry.at * 1000));
      const head = date === last ? [] : [el('h3', '', date)];
      last = date;
      return [...head, this.row(entry)];
    }));
  }

  row(entry) {
    const task = this.kind === 'tasks';
    const row = button('r-row', '', () => this.read(entry));
    const news = task && entry.state !== 'working' && entry.at > this.since;
    row.replaceChildren(el('b', '', task ? entry.order : entry.boss), el('small', '', [at(entry.at), task ? STATES[entry.state] : entry.velody, news ? '새 항목' : null].filter(Boolean).join(' · ')));
    row.classList.toggle('on', news);
    return row;
  }

  read(entry) {
    this.reading = entry;
    const task = this.kind === 'tasks';
    const b = button('r-x r-back', '‹', () => this.home());
    b.setAttribute('aria-label', '보관함 목록으로');
    const said = (who, text) => text && el('section', '', el('h2', '', who), el('p', 'r-kept', text));
    this.panel.replaceChildren(...[
      el('header', 'r-head', b, el('h1', '', KINDS[this.kind])),
      el('p', 'r-about', task ? `${dated(entry.at)} · ${STATES[entry.state]}` : dated(entry.at)),
      said('보스', task ? entry.order : entry.boss),
      task ? said('결과', entry.result || NO_RESULT[entry.state]) : said('벨로디', entry.velody),
    ].filter(Boolean));
    this.panel.scrollTop = 0;
  }
}
