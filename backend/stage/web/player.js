// Android owns the order and player. Keys identify visits, even when the same track occurs twice.
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
const cover = (url) => /^\/media\/heard\/[a-f0-9]{12}-cover\.webp$/.test(url) ? url : '';
const waiting = ({ id, title, artist }) => title && artist && !id.startsWith('velody-') ? `/cover?${new URLSearchParams({ title, artist })}` : ''; // the stage looks for it when the row comes into view
const text = (element, value) => { if (element.textContent !== value) element.textContent = value; };

function art(box, url, id) {
  const image = box.querySelector('img');
  let hue = 220;
  for (const c of id) hue = (hue * 31 + c.codePointAt(0)) % 360;
  box.style.setProperty('--hue', hue);
  image.onerror = () => { image.hidden = true; };
  image.hidden = !url;
  if (url) image.src = url;
  else image.removeAttribute('src');
}

export class Player {
  constructor(root, tell) {
    this.root = root;
    this.tell = tell;
    const find = (q) => root.querySelector(q);
    this.deck = find('.deck');
    this.sleeve = find('.sleeve');
    this.title = find('.credits strong');
    this.artist = find('.credits small');
    this.status = find('.mode');
    this.mini = find('.sleeve .art');
    this.release = find('.release');
    this.poster = find('.release .art');
    this.list = find('#playlist');
    this.songs = find('.songs');
    this.count = find('#playlist header span');
    this.return = find('#playlist footer button');
    this.curtain = find('.curtain');
    this.toggle = find('[data-play="toggle"]');
    this.buttons = [...root.querySelectorAll('[data-play]')];
    this.covers = new Map();
    root.addEventListener('click', (e) => {
      if (!e.isTrusted || root.hidden) return;
      const button = e.target.closest('button');
      if (!button || button.disabled) return;
      if (button === this.sleeve) return this.browse(!this.open);
      if (button === this.curtain) return this.browse(false);
      if (button === this.return) return this.center();
      if (button === this.poster) return this.dock();
      if (button.dataset.entry) {
        if (!this.open || (this.dragged && e.detail)) return;
        const entry = Number(button.dataset.entry);
        this.browse(false);
        if (entry !== this.entry) tell({ type: 'selectTrack', current: this.entry, entry });
        else if (!this.playing) tell({ type: 'music', action: 'resume' });
        return;
      }
      const action = button.dataset.play;
      if (!action) return;
      this.dock();
      tell({ type: 'music', action: action === 'toggle' ? this.playing ? 'pause' : 'resume' : action });
    });
    this.songs.addEventListener('scroll', () => this.foot(), { passive: true });
    this.songs.addEventListener('keydown', (e) => {
      const b = e.target.closest('[data-entry]');
      if (!b) return;
      const next = { ArrowDown: b.nextElementSibling, ArrowUp: b.previousElementSibling, Home: this.songs.firstElementChild, End: this.songs.lastElementChild }[e.key];
      if (next) { e.preventDefault(); next.focus(); }
    });
    // Capture only after the threshold: a tap still belongs to its row, a drag can finish outside it.
    let drag;
    this.songs.addEventListener('pointerdown', (e) => {
      if (!e.isPrimary || e.button !== 0) return;
      this.dragged = false;
      drag = { id: e.pointerId, y: e.clientY, top: this.songs.scrollTop };
    });
    this.songs.addEventListener('pointermove', (e) => {
      if (drag?.id !== e.pointerId) return;
      const dy = drag.y - e.clientY;
      if (!this.dragged && Math.abs(dy) > 6) {
        this.dragged = true;
        this.songs.setPointerCapture(e.pointerId);
      }
      if (this.dragged) this.songs.scrollTop = drag.top + dy;
    });
    for (const event of ['pointerup', 'pointercancel', 'blur']) addEventListener(event, () => { drag = null; });
    addEventListener('keydown', (e) => { if (e.key === 'Escape' && !e.defaultPrevented && this.back()) e.preventDefault(); });
    root.addEventListener('focusout', (e) => { if (e.relatedTarget && !root.contains(e.relatedTarget)) this.browse(false); });
    addEventListener('resize', () => { this.dock(); if (this.open) this.center(); });
    this.deck.addEventListener('transitionend', (e) => { if (e.propertyName === 'height' && this.open) this.center(); });
  }

  back() {
    if (this.open) this.browse(false);
    else if (this.flight) this.dock();
    else return false;
    return true;
  }

  browse(open) {
    if (!!this.open === open) return;
    this.open = open;
    this.root.classList.toggle('browsing', open);
    this.list.inert = !open;
    this.curtain.hidden = !open;
    this.sleeve.setAttribute('aria-expanded', String(open));
    this.tell({ type: 'browsing', open });
    if (open) {
      this.render();
      this.center();
    } else if (this.root.contains(document.activeElement)) this.sleeve.focus({ preventScroll: true });
  }

  listing({ current, entries }) {
    if (current !== this.entry || !Array.isArray(entries)) return;
    const index = entries.findIndex((row) => row.key === current && row.id === this.id);
    if (index < 0) return;
    this.index = index;
    this.entries = entries;
    this.sleeve.disabled = false;
    const ids = new Set(entries.map((row) => row.id));
    for (const id of this.covers.keys()) if (!ids.has(id)) this.covers.delete(id);
    if (this.open) this.render();
  }

  render() {
    const { index, entries, songs } = this;
    text(this.count, `Track ${index + 1} / ${entries.length}`);
    const focused = document.activeElement?.dataset.entry;
    const rows = entries.map((track, i) => {
      const b = document.createElement('button');
      b.dataset.entry = track.key;
      b.innerHTML = '<span class="art"><img alt="" loading="lazy" draggable="false"></span><span class="credits"><strong></strong><small></small></span><span class="time"></span>';
      art(b.firstElementChild, this.covers.get(track.id) || waiting(track), track.id);
      const title = track.title || 'Untitled';
      text(b.querySelector('strong'), title);
      text(b.querySelector('small'), track.artist);
      const label = i === index ? 'Current track' : i < index ? 'Previous track' : 'Next track';
      b.setAttribute('aria-label', `${label} ${title} ${track.artist}`);
      if (i === index) {
        b.setAttribute('aria-current', 'true');
        this.current = b;
        b.lastElementChild.before(this.sleeve.querySelector('.meters').cloneNode(true));
        text(b.lastElementChild, this.playing ? 'Playing' : 'Paused');
      } else if (track.duration > 0) {
        const seconds = Math.floor(track.duration / 1000);
        text(b.lastElementChild, `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`);
      }
      return b;
    });
    songs.replaceChildren(...rows);
    if (focused) rows.find((row) => row.dataset.entry === focused)?.focus({ preventScroll: true });
    this.foot();
  }

  center() {
    const { current, songs } = this;
    songs.scrollTop = current.offsetTop - (songs.clientHeight - current.offsetHeight) / 2;
    this.foot();
  }

  foot() {
    if (!this.open) return;
    const { current, songs } = this;
    const top = current.offsetTop - songs.scrollTop;
    const visible = top >= -1 && top + current.offsetHeight <= songs.clientHeight + 1;
    this.return.hidden = visible;
    this.return.previousElementSibling.hidden = !visible;
  }

  dock() {
    if (!this.flight) return;
    for (const animation of this.flight) animation.cancel();
    this.flight = null;
    this.deck.inert = false;
    this.release.hidden = true;
    this.root.classList.remove('opening');
  }

  clear() {
    this.browse(false);
    this.dock();
    this.root.hidden = true;
    this.id = this.entry = this.entries = this.current = null;
    this.covers.clear();
    this.songs.replaceChildren();
    for (const image of this.root.querySelectorAll('img')) image.removeAttribute('src');
  }

  update(track, state) {
    if (!track || track.id !== state?.id) {
      if (!this.root.hidden) this.clear();
      return;
    }
    const fresh = this.id !== track.id || this.entry !== state.entry;
    if (fresh) {
      this.browse(false);
      this.dock();
      this.entries = this.current = null;
      this.songs.replaceChildren();
      this.sleeve.disabled = true;
      this.awaiting = true;
      this.id = track.id;
      this.entry = state.entry;
      this.root.hidden = false;
    }
    const title = track.title || state.title || 'Preparing track';
    const release = /^\d{4}(-\d{2}){0,2}$/.test(track.released) ? track.released.replaceAll('-', '. ') : '';
    const credit = [track.artist || state.artist, release].filter(Boolean).join(' · ');
    text(this.title, title);
    text(this.artist, credit);
    const label = `${title} · Playlist`;
    if (this.sleeve.getAttribute('aria-label') !== label) this.sleeve.setAttribute('aria-label', label);
    const url = cover(track.cover) || this.covers.get(track.id);
    if (fresh || url !== this.art) {
      if (url) this.covers.set(track.id, url);
      this.art = url;
      art(this.mini, url, track.id);
      art(this.poster, url, track.id);
      if (this.current) art(this.current.firstElementChild, url, track.id);
    }
    if (this.playing !== state.playing || fresh) {
      this.playing = state.playing;
      this.root.classList.toggle('paused', !state.playing);
      this.toggle.setAttribute('aria-label', state.playing ? 'Pause' : 'Play');
      if (this.current) text(this.current.lastElementChild, state.playing ? 'Playing' : 'Paused');
    }
    text(this.status, !state.playing ? 'Paused' : state.repeatOne ? 'Repeat one' : state.shuffle ? 'Shuffle play' : track.radio ? 'Playing recommendations' : 'Continue with recommendations');
    for (const b of this.buttons) {
      const action = b.dataset.play;
      if ((action === 'previous' || action === 'next') && b.disabled === !!state[action]) b.disabled = !state[action];
      if (action === 'shuffle' || action === 'repeat_one') {
        if (b.disabled !== (state.shuffle == null)) b.disabled = state.shuffle == null;
        const pressed = String(!!state[action === 'shuffle' ? 'shuffle' : 'repeatOne']);
        if (b.getAttribute('aria-pressed') !== pressed) b.setAttribute('aria-pressed', pressed);
      }
    }
    const lyric = track.lyrics?.find((line) => line.t != null)?.t ?? Infinity;
    const room = lyric * 1000 - state.position - 220;
    if (this.awaiting && state.playing && (track.title || state.title)) {
      this.awaiting = false;
      if (state.position <= 600 && room > 750 && !this.open && !reduced.matches) this.intro(Math.min(2540, room));
    }
    if (this.flight) {
      text(this.release.querySelector('b'), title);
      text(this.release.querySelector('small'), credit);
      if (!state.playing || room < 100 || state.position > 2800) this.dock();
      else if (room < this.flight[0].effect.getComputedTiming().endTime - this.flight[0].currentTime) {
        for (const animation of this.flight) animation.currentTime = animation.effect.getComputedTiming().endTime - room;
      }
    }
  }

  intro(duration) {
    const pair = innerHeight < 615 && innerWidth > innerHeight;
    const floor = Math.min(innerHeight - 114, innerHeight <= 530 && innerWidth < 684 ? Infinity : this.root.querySelector('.transport').getBoundingClientRect().top);
    const size = Math.round(Math.max(90, Math.min(448, innerWidth * .84, innerHeight * .70, floor - 56 - (pair ? 0 : 80), pair ? innerWidth - 226 : Infinity)));
    const x = Math.round((innerWidth - size - (pair ? 178 : 0)) / 2), y = Math.max(44, Math.round(44 + (floor - 44 - size - (pair ? 0 : 70)) / 2));
    const { left, top, width } = this.mini.getBoundingClientRect();
    this.release.hidden = false;
    this.deck.inert = true;
    this.root.classList.add('opening');
    Object.assign(this.poster.style, { width: `${size}px`, height: `${size}px`, left: `${x}px`, top: `${y}px` });
    const credits = this.release.querySelector('div');
    Object.assign(credits.style, { left: pair ? `${x + size + 24}px` : '6%', width: pair ? '158px' : '88%', top: `${pair ? y + size / 2 - 28 : y + size + 16}px` });
    const timing = { duration, fill: 'both' }, offset = 1 - 540 / duration;
    this.flight = [
      this.poster.animate([{ transform: 'none' }, { transform: 'none', offset, easing: 'cubic-bezier(.34,.01,.14,1)' }, { transform: `translate(${left - x}px,${top - y}px) scale(${width / size})`, borderRadius: '21%' }], timing),
      this.release.animate([{ opacity: 1 }, { opacity: 1, offset }, { opacity: 0 }], timing),
      credits.animate([{ opacity: 1 }, { opacity: 1, offset }, { opacity: 0, offset: offset + (1 - offset) * .38 }], timing),
      this.deck.animate([{ opacity: 0 }, { opacity: 0, offset: offset + (1 - offset) * .58 }, { opacity: 1 }], timing),
    ];
    this.flight[0].onfinish = () => this.dock();
  }
}
