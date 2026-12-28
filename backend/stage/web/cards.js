// The cards of conversation support: what helps him right now, above whatever the stage shows. The server fills in a form (stage/cards.py), this draws it. A card goes by
// itself when it has been read; a touch keeps it, a swipe or its cross puts it away. What he did with it is told, so that she learns which ones he wants.
// An answer to what he said while a song plays lies here too, so that the song under it stays (kind `reply`).

/** An element with its class and what is in it; text is only ever text. */
export function el(tag, cls, ...inside) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  e.append(...inside.flat(3).filter((x) => x != null && x !== ''));
  return e;
}

const ACTIONS = { off: 'Turn off and continue', open: 'View history', repair: 'Fix', leave: 'Leave as is', dev_join: 'Combine', dev_apart: 'Keep separate', dev_drop: 'Discard', dev_ask: 'Decide', dev_list: 'View all' };
const KIND = { reply: 'Reply', answer: 'Answer', term: 'Term', person: 'Person', thing: 'Information', number: 'Number', point: 'Decision', song: 'Song', scripture: 'Scripture', hymn: 'Hymn', summary: 'Summary' };
const photo = (p) => el('figure', 'k-photo', Object.assign(new Image(), { src: `media/materials/${p.key}`, alt: p.of || '', decoding: 'async', draggable: false }));
const facts = (list) => el('dl', 'k-facts', (list || []).map(([label, value]) => el('div', '', el('dt', '', label), el('dd', '', value))));
const lines = (text) => String(text || '').split('\n').filter(Boolean).map((line) => el('p', line.startsWith('· ') ? 'k-text k-point' : 'k-text', line.replace(/^· /, '')));
const points = (list) => el('ul', 'k-items', list.map((item) => el('li', '', item)));

const BODY = {
  word: (f) => lines(f.text),
  note: (f) => lines(f.text),
  photo: (f) => (f.photos.length ? el('div', 'k-beside', photo(f.photos[0]), el('div', '', lines(f.text), f.facts ? facts(f.facts) : null)) : [...lines(f.text), f.facts ? facts(f.facts) : null]),
  gallery: (f) => [el('div', 'k-gallery', f.photos.map(photo)), ...lines(f.text)],
  facts: (f) => [facts(f.facts), ...lines(f.text)],
  number: (f) => [el('p', 'k-number', f.number, f.unit ? el('small', '', f.unit) : null), ...lines(f.text)],
  list: (f) => [points(f.items), ...lines(f.text)],
  compare: (f) => el('div', 'k-sides', f.sides.map((side) => el('section', '', el('h3', '', side.name), points(side.points)))),
  scripture: (f) => el('div', 'k-verses', f.verses.map(([n, words]) => el('p', '', el('b', '', n), words))),
  sheet: (f) => (f.photos.length ? el('div', 'k-sheet', photo(f.photos[0])) : null),
};

/** A card as it stands in the band and in the record. */
export function draw({ kind, form, pending }) {
  const body = [BODY[form.form]?.(form) ?? lines(form.text)].flat();
  return el('article', `k-card k-is-${form.form}`,
    el('header', '', el('div', '', KIND[kind] ? el('span', 'k-kind', KIND[kind]) : null, el('h2', '', form.title)), pending ? el('span', 'k-wait', 'Searching') : null),
    el('div', 'k-body', body),
    form.source ? el('p', 'k-source', form.source) : null);
}

const FAR = 72; // so far a finger has to carry a card to put it away

export class Cards {
  /** `send` goes to the stage server, `open(record)` shows what was said. */
  constructor({ send, open }) {
    Object.assign(this, { send, open, band: document.getElementById('cards'), cards: new Map() });
  }

  get busy() {
    return [...this.cards.values()].some((card) => card.m.life != null); // what lies there until he touches it is told again to the next page
  }

  /** News of a card: it comes, it has got its form, or it goes. */
  take(m) {
    const old = this.cards.get(m.id);
    if (m.gone) return old && this.close(old);
    if (old && JSON.stringify(old.m.form) === JSON.stringify(m.form) && old.m.pending === m.pending) return; // told again to a page that has it
    const card = { m, kept: old?.kept || m.life == null, el: draw(m) };
    const cross = el('button', 'k-close', '×');
    cross.type = 'button';
    cross.setAttribute('aria-label', 'Close card');
    cross.addEventListener('click', () => this.close(card, 'away'));
    card.el.append(cross);
    if (m.form.buttons?.length) {
      card.el.append(el('div', m.form.rows ? 'k-rows' : 'k-buttons', m.form.buttons.map((b) => { // `rows`: a list, each line of it goes on to its own
        const label = b.do === 'situation' ? (b.value ? 'Yes' : 'No') : Object.hasOwn(ACTIONS, b.do) ? ACTIONS[b.do] : b.label;
        const button = Object.assign(el('button', '', m.form.rows ? el('span', '', b.label) : label), { type: 'button' });
        button.addEventListener('click', () => this.answer(card, b));
        return button;
      })));
    }
    card.el.setAttribute('role', 'status');
    this.touch(card);
    this.cards.set(m.id, card);
    if (old) old.el.replaceWith(card.el);
    else this.band.prepend(card.el);
    if (!old) card.el.animate([{ opacity: 0, transform: 'translateY(-14px)' }, { opacity: 1, transform: 'none' }], { duration: 260, easing: 'cubic-bezier(.2,.8,.2,1)' });
    if (m.form.form === 'scripture' || m.form.form === 'sheet') for (const c of [...this.cards.values()]) if (c !== card && ['scripture', 'sheet'].includes(c.m.form.form)) this.close(c, 'read');
    if (card.kept) card.el.classList.add('k-kept');
    else if (!m.pending) this.live(card, Math.max(3, m.life - (old ? 0 : m.age || 0)));
    this.room();
  }

  /** The line at its lower edge is its clock. It rests with the page while nobody can see it, as all that moves does (`present` in stage.js). */
  live(card, seconds) {
    const line = el('i', 'k-life');
    card.el.append(line);
    card.clock = line.animate([{ transform: 'scaleX(1)' }, { transform: 'scaleX(0)' }], { duration: seconds * 1000, fill: 'forwards' });
    card.clock.onfinish = () => this.close(card, 'read');
  }

  /** The newest is whole. The one before it stays whole where there is room for two; what he keeps, and what he sings from, is a line with its title meanwhile; all else has had its time. */
  room() {
    const most = innerWidth > innerHeight && !document.body.classList.contains('performing') ? 2 : 1;
    const newest = [...this.cards.values()].reverse();
    newest.forEach((card, n) => {
      const stays = card.kept || ['scripture', 'sheet'].includes(card.m.form.form) || card.m.form.buttons?.length;
      if (n >= most && !stays) this.close(card, 'read');
      else card.el.classList.toggle('k-small', n >= most);
    });
    const floor = innerHeight - 112; // the mute button of the app
    for (const card of newest.slice(1)) if (card.el.isConnected && card.el.offsetTop + this.band.offsetTop + card.el.offsetHeight > floor) card.el.classList.add('k-small');
  }

  keep(card) {
    if (card.kept) return;
    card.kept = true;
    card.clock?.cancel();
    card.el.querySelector('.k-life')?.remove();
    card.el.classList.add('k-kept');
    this.send({ type: 'card', id: card.m.id, do: 'kept' });
  }

  answer(card, button) {
    if (button.do === 'open') this.open(button.value);
    else this.send({ type: 'support', do: button.do, value: button.value });
    this.close(card, 'read');
  }

  close(card, how) {
    if (this.cards.get(card.m.id) !== card) return;
    this.cards.delete(card.m.id);
    if (card.clock) card.clock.onfinish = null;
    if (how) this.send({ type: 'card', id: card.m.id, do: how });
    card.el.style.pointerEvents = 'none';
    card.el.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 180, fill: 'forwards' }).finished.then(() => card.el.remove(), () => card.el.remove());
    this.room();
  }

  touch(card) {
    const e = card.el;
    let from = null;
    e.addEventListener('pointerdown', (p) => {
      if (!p.target.closest('button')) from = { id: p.pointerId, x: p.clientX, y: p.clientY };
    });
    e.addEventListener('pointermove', (p) => {
      if (from?.id !== p.pointerId) return;
      const x = p.clientX - from.x;
      if (Math.abs(x) < 10 && !from.moves) return;
      from.moves = true;
      e.style.transform = `translateX(${x}px)`;
      e.style.opacity = `${Math.max(0.2, 1 - Math.abs(x) / 260)}`;
    });
    const over = (p) => {
      if (from?.id !== p.pointerId) return;
      const { x, y, moves } = from;
      from = null;
      if (p.type === 'pointerup' && moves && Math.abs(p.clientX - x) > FAR) return this.close(card, 'away');
      e.style.transform = e.style.opacity = '';
      if (p.type !== 'pointerup' || moves || Math.abs(p.clientY - y) > 10) return;
      if (e.classList.contains('k-small')) { // the one he turns to is the newest again
        this.cards.delete(card.m.id);
        this.cards.set(card.m.id, card);
        this.band.prepend(e);
        this.room();
      } else this.keep(card);
    };
    e.addEventListener('pointerup', over);
    e.addEventListener('pointercancel', over);
  }
}
