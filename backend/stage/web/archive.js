// His archive in his hands: the work he has handed over, with the documents it has placed for him, and what he and she have said, set as the talk it was. To read and
// to search. The sign in the top corner counts the work that has come to an end since he last opened it.
import { el } from './cards.js';
import { at, button, day, field } from './records.js';

const KINDS = { tasks: 'Tasks', talks: 'Conversations' };
const STATES = { working: 'In progress', done: 'Done', failed: 'Failed', stopped: 'Stopped' };
const NO_RESULT = { working: 'Still in progress.', done: 'No result was saved. For email, calendar, or file lookups, only the request is saved.', failed: 'No result was saved.', stopped: 'No result was saved.' };
const PLACED = 'You can open the new documents below.';
const COUNT_EVERY_MS = 15000;
const DRAWN_MS = 20000; // the pages of a document take longer to make than a list
const dated = (s) => `${day.format(new Date(s * 1000))} ${at(s)}`;
const said = (who, text) => text && el('p', `r-say r-${who}`, text);

/** What a document holds, set as it was written: words only, whatever stands in them. */
function written(blocks) {
  const out = [];
  let list = null;
  for (const block of blocks) {
    if (block.li !== undefined) {
      if (!list) out.push((list = el('ul', '')));
      list.append(el('li', '', block.li));
      continue;
    }
    list = null;
    if (block.table) out.push(el('div', 'r-table', el('table', '', block.table.map((row, i) => el('tr', '', row.map((cell) => el(i ? 'td' : 'th', '', cell)))))));
    else out.push(block.h !== undefined ? el('h2', '', block.h) : el('p', '', block.p));
  }
  return out;
}

const picture = (src, name) => {
  const img = Object.assign(new Image(), { src, alt: name, loading: 'lazy', draggable: false });
  img.addEventListener('click', () => img.classList.toggle('near')); // a page of paper is small on a phone
  return img;
};

/** What there is to see of a document that the server has read. */
function sheets(m) {
  if (m.pages) return m.pages.map((src, i) => picture(src, `${m.name}, page ${i + 1}`));
  if (m.image) return [picture(m.image, m.name)];
  if (m.html) {
    const frame = el('iframe', 'r-frame');
    frame.setAttribute('sandbox', '');
    frame.referrerPolicy = 'no-referrer';
    Object.assign(frame, { src: m.html, title: m.name });
    return [frame];
  }
  if (m.blocks) return written(m.blocks);
  return [el('p', 'r-none', m.note)];
}

export class Archive {
  constructor({ send }) {
    Object.assign(this, { send, kind: 'tasks', words: '', found: null, reading: null, opened: null, since: Infinity, fresh: 0, sign: document.getElementById('kept'), sheet: document.getElementById('archive') });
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
    if (this.sign.hidden) return;
    this.sheet.hidden = false;
    Object.assign(this, { kind: 'tasks', words: '', found: null, since: Infinity });
    this.home();
    this.ask('show');
  }

  close() {
    clearTimeout(this.waiting);
    this.sheet.hidden = true;
    this.reading = this.opened = null;
    this.panel.replaceChildren();
  }

  /** The back gesture: from a document to its task, from one task to the list, from there to the stage. */
  back() {
    if (!this.isOpen) return false;
    if (this.opened !== null) this.read(this.reading);
    else if (this.reading) this.home();
    else this.close();
    return true;
  }

  badge(fresh) {
    this.fresh = fresh;
    this.sign.classList.toggle('new', fresh > 0);
    this.sign.querySelector('b').textContent = fresh ? (fresh > 99 ? '99+' : String(fresh)) : '';
    this.sign.setAttribute('aria-label', fresh ? `Open Archive, ${fresh} new` : 'Open Archive');
  }

  /** `show` is the opening of the archive: from then on he has seen what is in it. `list` is a search. */
  ask(what, more = { value: this.words }, patience = 5000) {
    this.send({ type: 'archive', do: what, ...more });
    clearTimeout(this.waiting);
    this.waiting = setTimeout(() => (this.opened === null ? this.list : this.body)?.replaceChildren(el('p', 'r-none', 'Cannot reach Velody. Try opening the archive again.')), patience);
  }

  /** What the server has found. */
  take(m) {
    this.sign.hidden = m.locked === true;
    if (m.locked) return this.close();
    this.badge(m.fresh);
    if (m.do === 'open') {
      if (this.opened !== m.n || this.reading?.id !== m.value) return;
      clearTimeout(this.waiting);
      this.body.replaceChildren(...sheets(m), ...(m.more ? [el('p', 'r-none', 'Open this on your computer to see the rest.')] : []));
      this.panel.classList.toggle('r-full', !!m.html);
      return;
    }
    if (m.do === 'count' || !this.isOpen || m.value !== this.words) return;
    clearTimeout(this.waiting);
    if (m.do === 'show') this.since = m.since;
    this.found = { tasks: m.tasks, talks: m.talks };
    if (!this.reading) this.rows();
  }

  /** The panel, with nothing of what stood in it. */
  show(kind, ...inside) {
    this.panel.className = `r-panel ${kind}`;
    this.panel.replaceChildren(...inside);
    this.panel.scrollTop = 0;
  }

  home() {
    this.reading = this.opened = null;
    const x = button('r-x', '×', () => this.close());
    x.setAttribute('aria-label', 'Close');
    const search = field('Search Archive', (words) => {
      this.words = words;
      this.found = null;
      this.rows();
      this.ask('list');
    }, true);
    search.firstChild.value = this.words;
    this.chips = el('div', 'r-chips', Object.keys(KINDS).map((kind) => button('', KINDS[kind], () => {
      this.kind = kind;
      this.rows();
    })));
    this.list = el('div', 'r-list');
    this.show('', el('div', 'r-top', el('header', 'r-head', el('h1', '', 'Archive'), x), search, this.chips), this.list);
    this.rows();
  }

  rows() {
    Object.keys(KINDS).forEach((kind, i) => {
      const chip = this.chips.children[i];
      chip.className = kind === this.kind ? 'on' : '';
      chip.setAttribute('aria-pressed', String(kind === this.kind));
      chip.textContent = this.words && this.found ? `${KINDS[kind]} ${this.found[kind].length}` : KINDS[kind];
    });
    const talk = this.kind === 'talks';
    const entries = this.found?.[this.kind];
    this.list.className = talk ? 'r-list r-talk' : 'r-list';
    this.panel.scrollTop = 0;
    if (!entries?.length) {
      const none = !entries ? 'Loading…' : this.words ? 'No matches found.' : `Nothing in ${KINDS[this.kind]} yet.`;
      return this.list.replaceChildren(el('p', 'r-none', none));
    }
    let last = '';
    // A talk is read downwards, to the latest at its end; of the work the latest stands on top.
    this.list.replaceChildren(...(talk ? entries.toReversed() : entries).flatMap((entry) => {
      const date = day.format(new Date(entry.at * 1000));
      const head = date === last ? [] : [el('h3', '', date)];
      last = date;
      return [...head, talk ? this.turn(entry) : this.row(entry)];
    }));
    if (talk) this.panel.scrollTop = this.panel.scrollHeight;
  }

  turn(entry) {
    return el('div', 'r-turn', said('boss', entry.boss), said('velody', entry.velody), el('time', '', at(entry.at)));
  }

  row(entry) {
    const row = button('r-row', '', () => this.read(entry));
    const news = entry.state !== 'working' && entry.at > this.since;
    const files = entry.files.length ? `Documents: ${entry.files.length}` : null;
    row.replaceChildren(el('b', '', entry.order), el('small', '', [at(entry.at), STATES[entry.state], files, news ? 'New' : null].filter(Boolean).join(' · ')));
    row.classList.toggle('on', news);
    return row;
  }

  header(title, label, press) {
    const b = button('r-x r-back', '‹', press);
    b.setAttribute('aria-label', label);
    return el('header', 'r-head', b, el('h1', '', title));
  }

  read(entry) {
    this.reading = entry;
    this.opened = null;
    const papers = entry.files.map((name, n) => {
      const paper = button('r-row r-doc', '', () => this.paper(n));
      paper.replaceChildren(el('b', '', name), el('small', '', 'Tap to open'));
      return paper;
    });
    this.show(
      '',
      this.header('Task', 'Back to Archive', () => this.home()),
      el('p', 'r-about', `${dated(entry.at)} · ${STATES[entry.state]}`),
      el('div', 'r-talk', said('boss', entry.order), said('velody', entry.result || (papers.length ? PLACED : NO_RESULT[entry.state]))),
      ...(papers.length ? [el('section', '', el('h2', '', 'Documents'), papers)] : []),
    );
  }

  /** One of the documents of the task that is read. */
  paper(n) {
    this.opened = n;
    this.body = el('div', 'r-sheets', el('p', 'r-none', 'Loading…'));
    this.show('r-paper', this.header(this.reading.files[n], 'Back to task', () => this.read(this.reading)), this.body);
    this.ask('open', { value: this.reading.id, n }, DRAWN_MS);
  }
}
