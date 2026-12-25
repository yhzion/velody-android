// Playback is owned by the phone. Never infer shuffle, repeat or the next track from a tap.
export class Player {
  constructor(root, request) {
    this.root = root;
    this.title = root.querySelector('strong');
    this.artist = root.querySelector('small');
    this.image = root.querySelector('img');
    this.image.onerror = () => { this.image.hidden = true; };
    this.sleeve = root.querySelector('.sleeve');
    this.status = root.querySelector('.status');
    this.toggle = root.querySelector('[data-play="toggle"]');
    this.buttons = [...root.querySelectorAll('button[data-play]')];
    root.addEventListener('click', (e) => {
      const button = e.target.closest('[data-play]');
      if (!button || button.disabled || root.hidden || !e.isTrusted) return;
      const action = button.dataset.play;
      request(action === 'toggle' ? this.playing ? 'pause' : 'resume' : action);
    });
    addEventListener('resize', () => this.dock());
  }

  dock() {
    for (const a of this.flight ?? []) a.cancel();
    this.flight = null;
  }

  clear() {
    this.dock();
    this.root.hidden = true;
    this.id = null;
    this.art = null;
    this.image.removeAttribute('src');
    this.image.hidden = true;
  }

  update(track, state) {
    if (!track || track.id !== state?.id) {
      if (!this.root.hidden) this.clear();
      return;
    }
    const fresh = this.id !== track.id;
    if (fresh) this.awaiting = true;
    if (this.root.hidden) this.root.hidden = false;
    this.id = track.id;
    const title = track.title || '노래 준비 중';
    const release = /^\d{4}(-\d{2}){0,2}$/.test(track.released) ? track.released.replaceAll('-', '. ') : '';
    const credit = [track.artist, release].filter(Boolean).join(' · ');
    if (this.title.textContent !== title) this.title.textContent = title;
    if (this.artist.textContent !== credit) this.artist.textContent = credit;
    if (this.art !== track.cover) {
      this.art = track.cover;
      this.image.hidden = !/^\/media\/heard\/[a-f0-9]{12}-cover\.webp$/.test(this.art);
      if (!this.image.hidden) this.image.src = this.art;
    }
    this.playing = state.playing;
    if (this.root.classList.contains('paused') === state.playing || fresh) {
      this.root.classList.toggle('paused', !state.playing);
      this.toggle.setAttribute('aria-label', state.playing ? '일시정지' : '이어듣기');
    }
    const mode = state.repeatOne ? '한 곡 반복' : track.radio ? '추천 곡 재생 중' : '추천 이어듣기';
    const status = mode + (state.playing ? '' : ' · 일시정지');
    if (this.status.textContent !== status) this.status.textContent = status;
    for (const b of this.buttons) {
      const action = b.dataset.play;
      if ((action === 'previous' || action === 'next') && b.disabled === !!state[action]) b.disabled = !state[action];
      if (action === 'shuffle' || action === 'repeat_one') {
        if (b.disabled !== (state.shuffle == null)) b.disabled = state.shuffle == null;
        const pressed = String(!!state[action === 'shuffle' ? 'shuffle' : 'repeatOne']);
        if (b.getAttribute('aria-pressed') !== pressed) b.setAttribute('aria-pressed', pressed);
      }
    }
    if (this.awaiting && state.playing && track.title) {
      this.awaiting = false;
      this.open(track, state.position / 1000);
    } else if (this.flight) {
      if (!state.playing || state.position >= 1800 || (track.lyrics?.[0]?.t ?? Infinity) < 1.9) this.dock();
      else this.describe();
    }
  }

  describe() {
    const reveal = this.root.querySelector('.release');
    reveal.querySelector('b').textContent = this.title.textContent;
    reveal.querySelector('span').textContent = this.artist.textContent;
    return reveal;
  }

  open(track, t) {
    this.dock();
    const room = Math.min(1.75, (track.lyrics?.[0]?.t ?? Infinity) - 0.25) - t;
    if (room < 0.7 || t > 0.6 || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const cover = this.sleeve.querySelector('.art');
    const { x, y, width } = cover.getBoundingClientRect();
    const big = Math.min(224, innerWidth * 0.42, innerHeight * 0.35);
    const move = `translate(${(innerWidth - big) / 2 - x}px, ${(innerHeight - big) / 2 - 39 - y}px) scale(${big / width})`;
    const duration = room * 1000, stop = 1 - 540 / duration;
    const reveal = this.describe();
    const end = { duration, easing: 'linear' };
    this.flight = [
      cover.animate([{ transform: move }, { transform: move, offset: stop, easing: 'cubic-bezier(.22,.72,.21,1)' }, { transform: 'none' }], end),
      reveal.animate([{ opacity: 1 }, { opacity: 1, offset: stop }, { opacity: 0, offset: stop + 0.7 * (1 - stop) }, { opacity: 0 }], end),
      this.sleeve.querySelector('.credits').animate([{ opacity: 0 }, { opacity: 0, offset: 0.87 }, { opacity: 1 }], end),
      this.sleeve.animate([{ backgroundColor: 'transparent', boxShadow: 'none' }, { backgroundColor: 'transparent', boxShadow: 'none', offset: 0.87 }, {}], end),
    ];
    this.flight[0].onfinish = () => { this.flight = null; };
  }
}
