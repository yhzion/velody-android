// The dances she knows, the choreography of a song made of them, and her dancing it. The moves are tables: four poses per count,
// one byte per number, from the notation in dance/dances.json and from recordings of dancers (tools/dance). While she dances
// nothing is worked out and nothing is allocated.
import { AT, PAIR, REST, SIGN, SIZE } from './body.js';
import { KEYS, read, STEP, table } from './moves.js';

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));

/** The pose of a move at a count, whole or between two; before its first and after its last count it stands still. */
export function sample(move, count, mirrored, out) {
  const { data, counts, keys = KEYS } = move;
  const last = counts * keys;
  const at = clamp(count * keys, 0, last);
  const i = Math.min(last - 1, Math.floor(at));
  const f = at - i;
  const a = Math.max(0, i - 1) * SIZE, b = i * SIZE, c = b + SIZE, d = Math.min(last, i + 2) * SIZE;
  const f2 = f * f, f3 = f2 * f;
  const wa = (2 * f2 - f - f3) / 2, wb = (3 * f3 - 5 * f2 + 2) / 2, wc = (4 * f2 + f - 3 * f3) / 2, wd = (f3 - f2) / 2;
  for (let k = 0; k < SIZE; k++) {
    const v = (data[a + k] * wa + data[b + k] * wb + data[c + k] * wc + data[d + k] * wd) * STEP[k];
    if (mirrored) out[PAIR[k]] = v * SIGN[PAIR[k]];
    else out[k] = v;
  }
  if (out[AT.lift] < 0) out[AT.lift] = 0;
  return out;
}

export const TIPS = 6; // of each hand: how straight thumb to little finger are, and how near thumb and index
/** What her fingers do at a count of a move, 0..1, the left hand first. */
export function fold({ fingers, counts, keys }, count, out) {
  const at = clamp(count * keys, 0, counts * keys);
  const i = Math.min(counts * keys - 1, Math.floor(at)), f = at - i;
  for (let k = 0, a = i * 2 * TIPS; k < 2 * TIPS; k++, a++) out[k] = (fingers[a] + (fingers[a + 2 * TIPS] - fingers[a]) * f) / 9;
  return out;
}

// ------------------------------------------------------------------ what she knows

const bytes = (text, Kind = Int8Array) => {
  const s = atob(text);
  const out = new Kind(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
};
const json = (url) => fetch(url).then((r) => (r.ok ? r.json() : null)).catch(() => null);

/** Whether the second half of a move is the mirror of its first: then it need not be danced to the other side as well. */
function even({ data, counts, keys = KEYS }) {
  const half = (counts * keys) / 2;
  let far = 0;
  for (let i = 0; i < half; i++) for (let k = 4; k < SIZE; k++) far += Math.abs(data[i * SIZE + PAIR[k]] * SIGN[PAIR[k]] - data[(i + half) * SIZE + k]);
  return far / (half * (SIZE - 4)) < 6; // of 127
}

/** A table that was learned from a dancer, with that of the fingers if there is one; null when it is broken. */
function learnt({ table, counts, keys, fingers }) {
  const data = bytes(table), tips = fingers ? bytes(fingers, Uint8Array) : null;
  const rows = counts * keys + 1;
  return data.length === rows * SIZE ? { data, counts, keys, even: true, fingers: tips?.length === rows * 2 * TIPS ? tips : null } : null;
}

export class Repertoire {
  constructor(get = json) {
    this.get = get;
    this.moves = {}; // name -> { name, style, counts, energy, says, and data once it is needed }
    this.styles = {}; // style -> names
    this.show = {}; // style -> the two that show it best
    // written in counts; from recordings that may be passed on; and those that this workstation has converted for itself
    this.ready = Promise.all([get('dance/dances.json'), get('dance/recorded.json'), get('media/dance/recorded.json')]).then((all) => all.forEach((styles) => styles && this.add(styles)));
  }

  add(styles) {
    for (const [style, { moves, show }] of Object.entries(styles)) {
      if (show) this.show[style] = show;
      const names = (this.styles[style] ??= []);
      for (const [name, m] of Object.entries(moves)) {
        this.moves[name] = { ...m, name, style, counts: m.counts ?? parseInt(m.text, 10) };
        if (!names.includes(name)) names.push(name);
      }
    }
  }

  /** The move with its table; it is made when it is first asked for (half a millisecond). */
  move(name) {
    const m = this.moves[name];
    if (m && !m.data) {
      m.data = m.table ? bytes(m.table) : table(read(m.text));
      m.even = even(m);
    }
    return m;
  }

  /** The point choreography of a song: learned from a dancer (a table of its own), or written for this song. `full`: the whole dance, as far as it was seen. */
  point({ name, table: learned, text, counts, keys, fingers, full, says, hands }) {
    const own = { name: `point ${name}`, style: 'own', energy: 5, says, hands };
    if (learned) {
      const m = learnt({ table: learned, counts, keys, fingers });
      const whole = full && learnt(full);
      return m && { ...own, ...m, full: whole && { ...own, ...whole, name: `all of ${name}`, from: full.from, seen: full.seen } };
    }
    const m = read(text);
    if (!m) return null;
    const move = { ...own, counts: m.counts, data: table(m) };
    return { ...move, even: even(move) };
  }

  /** A move of somebody's own, written in counts. */
  own(text, name = `own ${text}`) {
    if (!this.moves[name]) {
      const m = read(text);
      if (!m) return null;
      this.moves[name] = { name, style: 'own', energy: 3, counts: m.counts, says: 'her own', data: table(m) };
    }
    return this.moves[name];
  }
}

// ------------------------------------------------------------------ choreography

/** Which limbs a word like "armR legs" lets grow. She is a drop without any; only where a hook begins, for two phrases, may a step have them that needs them, and the last pose. */
export function grown(limbs, mirrored = false) {
  if (!limbs) return null;
  const [l, r] = [+/arms|armL/.test(limbs), +/arms|armR/.test(limbs)];
  return { armL: mirrored ? r : l, armR: mirrored ? l : r, legs: +/legs/.test(limbs) };
}

const random = (text) => {
  let seed = [...String(text)].reduce((h, c) => Math.imul(h ^ c.charCodeAt(0), 16777619), 2166136261);
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};
const mean = (list) => list.reduce((s, v) => s + v, 0) / (list.length || 1);

/** How her counts lie on the beats: which beat is a one, how many beats a bar has, and how many beats one count takes. */
export function countsOf(beats) {
  const { beats: b, downbeats } = beats;
  const gaps = b.slice(1).map((t, i) => t - b[i]).sort((x, y) => x - y);
  const beat = gaps[gaps.length >> 1] || 60 / (beats.tempo || 110);
  const bars = downbeats?.length > 4 ? downbeats.slice(1).map((d, i) => d - downbeats[i]).sort((x, y) => x - y) : [4];
  const metre = bars[bars.length >> 1] === 3 || bars[bars.length >> 1] === 6 ? 3 : 4;
  // Nobody dances 170 counts a minute for three minutes, or 55.
  const per = metre === 3 ? (beat < 0.27 ? 3 : 1) : beat < 0.375 ? 2 : beat > 0.95 ? 0.5 : 1;
  const first = downbeats?.length ? downbeats[0] : beats.downbeatPhase || 0;
  return { first: per > 1 && metre === 4 ? first % (4 * per) : first, metre, per, beat, phrase: metre === 3 ? 6 : 8 };
}

/** What each section is in the song: from its energy, its place and whether anybody sings. */
export function partsOf(beats, lyrics) {
  const { sections, duration, fps } = beats;
  const parts = sections.map((start, k) => {
    const end = sections[k + 1] ?? duration;
    const level = beats.energy?.length ? mean(beats.energy.slice(Math.floor(start * fps), Math.ceil(end * fps))) : 0.6;
    const sung = (lyrics ?? []).filter((l) => l.t >= start - 0.6 && l.t < end - 0.6);
    return { start, end, level, sung: sung.length, words: sung.map((l) => l.text).join(' ') };
  });
  const sorted = parts.map((p) => p.level).sort((a, b) => a - b);
  const high = sorted[Math.floor(sorted.length * 0.66)] ?? 1, low = sorted[Math.floor(sorted.length * 0.25)] ?? 0;
  parts.forEach((p, k) => {
    const again = p.sung && parts.some((q, j) => j !== k && q.words && (q.words === p.words || share(q.words, p.words) > 0.6));
    p.is = !p.sung && lyrics?.length ? (k === 0 || p.level < high * 0.85 ? (k === parts.length - 1 ? 'end' : 'open') : 'break')
      : p.level >= high && (again || p.level > low * 1.15) ? 'hook' : p.level <= low && k > 0 ? 'quiet' : 'verse';
  });
  if (!parts.some((p) => p.is === 'hook')) parts.reduce((a, p) => (p.level > a.level ? p : a), parts[0]).is = 'hook';
  parts.forEach((p, k) => { if (p.is === 'verse' && parts[k + 1]?.is === 'hook') p.builds = true; });
  return parts;
}
function share(a, b) {
  const [x, y] = [new Set(a.toLowerCase().split(/\s+/)), new Set(b.toLowerCase().split(/\s+/))];
  return [...x].filter((w) => y.has(w)).length / Math.max(1, Math.min(x.size, y.size));
}

const WANT = { open: [1, 3], verse: [2, 3], quiet: [1, 2], hook: [4, 5], break: [4, 5], end: [1, 3] };
const OFTEN = 3; // times that a song shows a move which is not its signature, as long as there are others
const SCALE = { open: 0.75, verse: 0.85, quiet: 0.65, hook: 1.12, break: 1.15, end: 0.8 };

/** A choreography for the whole song: phrases of eight counts, each with a move, that begin on a one.
 *  `plan` is what a model has chosen, all of it optional: { styles, hook: [moves], final, sections: { number: [moves] }, own: { name: text } }. */
export function compose({ beats, lyrics, id, title, along }, repertoire, plan = {}) {
  const clock = countsOf(beats);
  const { phrase, per, first } = clock;
  const chance = random(id ?? title ?? '');
  for (const [name, text] of Object.entries(plan.own ?? {})) if (!repertoire.styles[repertoire.moves[name]?.style]) repertoire.own(text, name);
  const known = (list) => (list ?? []).map((n) => repertoire.moves[n]).filter(Boolean);
  const fits = (m) => m.style === 'own' || (clock.metre === 3 ? m.counts % 3 === 0 || 6 % m.counts === 0 : m.counts % 3 !== 0);
  const dances = (list) => (list ?? []).filter((s) => repertoire.styles[s]?.some((n) => fits(repertoire.moves[n]))); // nobody waltzes in four
  let styles = dances(plan.styles);
  if (!styles.length) styles = dances(fallback(clock, beats));
  if (!styles.length) styles = dances(Object.keys(repertoire.styles)).slice(0, 1);
  const all = styles.flatMap((s, k) => repertoire.styles[s].map((n) => ({ ...repertoire.moves[n], far: k }))).filter(fits);
  const parts = partsOf(beats, lyrics);
  const uses = new Map();
  let last = '';
  let before = '';
  const pick = ([from, to], among = all) => {
    const near = (m) => Math.max(0, from - m.energy, m.energy - to);
    const list = among.filter((m) => m.name !== last && m.name !== before);
    const best = (list.length ? list : among).map((m) => [near(m) * 3 + (uses.get(m.name) ?? 0) * 1.4 + m.far * 0.7 + chance(), m]).sort((a, b) => a[0] - b[0])[0];
    return best?.[1];
  };
  const lively = all.filter((m) => m.energy >= 4);
  const signs = known(plan.hook).filter(fits);
  while (signs.length < 2) {
    const m = pick([4, 5], (lively.length > 1 ? lively : all).filter((m) => !signs.some((s) => s.name === m.name)));
    if (!m) break;
    signs.push(m);
    uses.set(m.name, 1);
  }
  const { beats: b } = beats;
  const total = Math.floor((b.length - 1 - first) / per);
  const countAt = (t) => {
    let i = b.findIndex((x) => x > t + clock.beat * 0.5);
    if (i < 0) i = b.length;
    return (i - 1 - first) / per;
  };
  const bar = clock.metre;
  const slots = [];
  const put = (from, counts, m, is, mirrored = false, signed = false) => {
    slots.push({ from, counts, name: m.name, is, mirrored, scale: SCALE[is], limbs: signed ? grown(m.limbs, mirrored) : null });
    uses.set(m.name, (uses.get(m.name) ?? 0) + 1);
    [before, last] = [last, m.name];
  };
  const nearest = (t) => { // a count of its own, wherever the bars were thought to begin
    let i = b.findIndex((x) => x > t);
    if (i < 0) i = b.length;
    const c = i > 0 ? i - 1 + (t - b[i - 1]) / ((b[i] ?? b[i - 1] + clock.beat) - b[i - 1]) : 0;
    return Math.round((c - first) / per);
  };
  const hooks = []; // counts on which a hook begins
  const starts = parts.map((p, k) => (k ? Math.round(countAt(p.start) / bar) * bar : Math.min(0, -Math.ceil(first / per / bar) * bar)));
  parts.forEach((p, k) => {
    const end = k + 1 < parts.length ? starts[k + 1] : total;
    const own = known(plan.sections?.[k]).filter(fits);
    const [hook, want] = [p.is === 'hook', WANT[p.is]];
    if (hook) for (let c = starts[k]; c + phrase <= end; c += phrase * 4) hooks.push(c);
    // The next of a list that is not worn out yet; else what is fresh in the repertoire.
    const next = (list, n) => {
      const m = list[n % (list.length || 1)];
      return m && m.name !== last && m.name !== before && (uses.get(m.name) ?? 0) < OFTEN ? m : pick(want);
    };
    for (let c = starts[k], n = 0; c < end; n++) {
      const left = end - c;
      const counts = left >= phrase + bar || left === phrase ? phrase : left > phrase ? phrase : Math.max(1, left);
      const final = k === parts.length - 1 && c + counts >= end;
      // A hook begins with the signature move and has the second one in its middle; between them something else every time.
      const signed = final || (hook && n % 8 === 0);
      let m;
      if (final) m = known([plan.final])[0] ?? signs[0];
      else if (signed) m = signs[0];
      else if (hook && n % 8 === 2) m = signs[1] ?? signs[0];
      else if (p.builds && c + counts >= end) m = pick([4, 4]);
      else m = next(own, hook ? n >> 1 : n);
      if (m?.name === last) m = pick(want) ?? m;
      if (!m) break;
      const mirrored = n % 2 === 1 && !hook;
      const is = final ? 'end' : p.is;
      if (counts === 8 && m.counts <= 2 && !signed) { // eight counts of so short a move are too many
        put(c, 4, m, is, mirrored);
        const other = pick(want, all.filter((o) => o.counts <= 4)) ?? m;
        put(c + 4, 4, other, is, mirrored);
      } else put(c, counts, m, is, mirrored, signed || (hook && n % 8 === 2));
      c += counts;
    }
  });
  const busy = along ? [nearest(along.from), nearest(along.till + 1)] : null; // then she has something else to do, and she sets out for a dance 0.7 s before it
  const move = plan.point && repertoire.point(plan.point);
  const danced = plan.point === null ? slots.map((s) => ({ ...s, limbs: null })) : pointed(slots, move, plan.point?.at?.map(nearest) ?? hooks, busy, total);
  return { ...clock, styles, slots: danced, parts, total, dancers: plan.point?.dancers ?? 1, comes: danced.find((s) => s.is === 'point')?.from ?? Infinity, busy, whole: move?.full ? wholes(danced, busy, total) : [] };
}

const BAR = 4; // counts: less of a dance is not worth growing arms for
const PHRASE = 16; // so long she keeps her place in the space of a song while she dances all of it
/** The stretches, in counts, in which she dances all that was learned of the song's dance. A short gap between two parts of it belongs to it, and so
 *  does what is short before the first and behind the last; what she does instead of dancing does not. */
function wholes(slots, busy, total) {
  const apart = (a, z) => busy && busy[0] < z && busy[1] > a;
  const spans = [];
  for (const { is, from, counts } of slots) {
    if (is !== 'point') continue;
    const last = spans.at(-1);
    if (last && from - last[1] <= PHRASE && !apart(last[1], from)) last[1] = from + counts;
    else spans.push([from, from + counts]);
  }
  if (spans.length && spans[0][0] <= PHRASE && !apart(0, spans[0][0])) spans[0][0] = -Infinity;
  if (spans.length && total - spans.at(-1)[1] <= PHRASE && !apart(spans.at(-1)[1], total)) spans.at(-1)[1] = Infinity;
  return spans;
}

/** The choreography with the point of the song in its places, or with all that was seen of its dance. There she has arms and legs, and nowhere else. */
function pointed(slots, move, at, busy, total) {
  if (!move) return slots;
  const long = move.counts < 8 ? 8 : move.counts;
  const as = { is: 'point', mirrored: false, scale: 1, limbs: { armL: 1, armR: 1, legs: 1, bold: 1 }, hands: move.hands };
  const places = [];
  const { full } = move;
  for (const [a, z] of full?.seen ?? []) {
    const [from, end] = [Math.max(slots[0]?.from ?? 0, full.from + a), Math.min(total, full.from + z)];
    for (const [p, q] of busy ? [[from, Math.min(end, busy[0])], [Math.max(from, busy[1]), end]] : [[from, end]]) {
      if (q - p < BAR) continue;
      for (let c = p; c < q;) { // `skip`: where in its table such a part begins
        const counts = q - c < PHRASE + BAR ? q - c : PHRASE;
        places.push({ ...as, from: c, counts, name: full.name, move: full, skip: c - full.from });
        c += counts;
      }
    }
  }
  const free = (from, end) => end <= total && !(busy && from < busy[1] && end > busy[0]) && places.every((p) => p.from >= end || p.from + p.counts <= from);
  for (const p of places) p.point = at.some((c) => c < p.from + p.counts && c + long > p.from); // the rest of a whole dance does not steer the camera
  for (const from of at) if (free(from, from + long)) places.push({ ...as, from, counts: long, name: move.name, move });
  if (!places.length) return slots;
  places.sort((x, y) => x.from - y.from);
  const out = [...places];
  for (const s of slots) { // whatever else she does gives way
    let { from } = s;
    const end = s.from + s.counts;
    for (const p of places) {
      if (p.from >= end || p.from + p.counts <= from) continue;
      if (p.from > from) out.push({ ...s, from, counts: p.from - from, limbs: null });
      from = p.from + p.counts;
    }
    if (from < end) out.push({ ...s, from, counts: end - from, limbs: null });
  }
  return out.sort((x, y) => x.from - y.from);
}

/** The dances for a song of which nothing is known but how it sounds. */
function fallback({ metre, beat }, beats) {
  const level = beats.energy?.length ? mean(beats.energy) : 0.6;
  const counts = 60 / beat;
  if (metre === 3) return ['waltz', 'sway', 'ballet'];
  if (level < 0.3 || counts < 72) return ['sway', 'contemporary'];
  return counts < 100 ? ['hiphop', 'popping', 'kpop'] : counts < 118 ? ['kpop', 'hiphop', 'disco'] : counts < 132 ? ['house', 'disco', 'kpop'] : counts < 150 ? ['kpop', 'house', 'jazz'] : ['shuffle', 'swing', 'silly'];
}

// ------------------------------------------------------------------ dancing

export class Dancer {
  constructor(repertoire = new Repertoire()) {
    this.repertoire = repertoire;
    this.score = null; // the choreography
    this.wish = null; // moves that somebody has asked for: { from, moves, limbs }
    this.asked = null; // the limbs that a wish wants
    this.limbs = null; // those that the move she is in wants
    this.hands = null; // and how it holds its hands
    this.fingers = null; // or what every finger does, if somebody has seen it
    this.tips = new Float32Array(2 * TIPS);
    this.slot = -1;
    this.cursor = 0;
    this.scale = 1;
    this.now = ''; // the move she is in
    this.many = 1; // dance now, she among them: a group comes with the first step of its own dance
    this.b = REST.slice();
    this.c = REST.slice();
    this.held = REST.slice(); // where she was when the choreography changed under her
    this.since = -9;
    this.last = 0;
  }

  /** A song with its beats; the same song with better ones or another plan goes on where it is. */
  learn(song, plan) {
    if (!song?.beats?.beats?.length) return this.forget();
    if (this.id !== song.id) { // its clock begins anew
      this.wish = null;
      this.since = -9;
      this.last = 0;
    }
    const now = this.id === song.id && this.score && this.last > 0 ? this.score.slots[this.slot] : null;
    const same = now && song.beats.beats.length === this.beats.length && song.beats.beats.every((t, i) => Math.abs(t - this.beats[i]) < 0.02);
    this.id = song.id;
    this.beats = song.beats.beats;
    this.score = compose(song, this.repertoire, plan);
    if (same) { // the phrase she is in is danced to its end, and a point that has begun without her waits for its next place
      const [from, end] = [now.from, now.from + now.counts];
      const { slots } = this.score;
      const cut = (s, a, z) => ({ ...s, from: a, counts: z - a, ...(s.skip != null ? { skip: s.skip + a - s.from } : a === s.from && z === s.from + s.counts ? {} : { limbs: null }) }); // a whole dance can be joined anywhere
      const before = slots.filter((s) => s.from < from).map((s) => cut(s, s.from, Math.min(from, s.from + s.counts)));
      const after = slots.filter((s) => s.from + s.counts > end && (s.from >= end || s.is !== 'point' || s.skip != null)).map((s) => cut(s, Math.max(end, s.from), s.from + s.counts));
      this.score.slots = [...before, { ...now, counts: (after[0]?.from ?? end) - from }, ...after];
    } else if (now) this.leave();
    this.slot = -1;
    this.cursor = 0;
    this.queue = [...new Set([...this.score.slots.filter((s) => !s.move).map((s) => s.name), ...(this.queue ?? [])])]; // their tables first, one by one
    return this.score;
  }

  /** Something else follows in the middle of a move: she goes on from where she is. */
  leave() {
    this.held.set(this.b);
    this.since = this.last;
  }

  forget() {
    this.score = this.wish = this.asked = this.limbs = this.hands = this.fingers = null;
    this.id = undefined;
    this.many = 1;
  }

  /** Before any song: all tables, one by one, as there is time. */
  warm() {
    this.queue ??= Object.keys(this.repertoire.moves);
  }

  /** Makes one table that will be needed. Called between frames that have time. */
  prepare() {
    while (this.queue?.length) if (!this.repertoire.moves[this.queue[0]]?.data) return void this.repertoire.move(this.queue.shift());
    else this.queue.shift();
  }

  /** `moves`: names, styles and moves in counts, as a cue has them, from the next one after `t` on; null: the choreography goes on. */
  ask(moves, t = 0, limbs = '') {
    if (!moves) {
      if (this.wish) this.leave();
      this.wish = this.asked = this.limbs = null;
      return;
    }
    const { repertoire } = this;
    const list = [];
    for (const part of String(moves).split(/,\s+(?=[123468]\s[\w\s.-]*\|)|,\s*(?=[a-z])/i)) {
      const text = part.trim();
      if (text.includes('|')) list.push(repertoire.own(text));
      else {
        const [, name, times] = /^([\w-]+)(?:\s*x\s*(\d))?/i.exec(text) ?? [];
        const names = repertoire.styles[name] ?? (repertoire.moves[name] ? Array(clamp(Number(times) || 1, 1, 8)).fill(name) : []);
        for (const n of names) list.push(repertoire.move(n));
      }
    }
    const rest = /^\s*rest\b/.test(moves);
    const good = list.filter(Boolean);
    if (!good.length && !rest) return;
    const one = this.score ? Math.ceil((this.countAt(t) - 0.3) / this.score.metre) * this.score.metre : 0;
    this.wish = { from: one, moves: good, phrase: this.score?.phrase ?? 8 };
    this.asked = grown(limbs);
  }

  countAt(t) {
    const { beats: b, score } = this;
    let i = this.cursor;
    if (b[i] > t) i = 0;
    while (i < b.length - 1 && b[i + 1] <= t) i++;
    this.cursor = i;
    const gap = (b[i + 1] ?? b[i] + score.beat) - b[i];
    return (i + (t - b[i]) / gap - score.first) / score.per;
  }

  /** Whether at second `t` of the song she is in a stretch of all of its dance. */
  whole(t) {
    if (!this.score?.whole.length) return false;
    const count = this.countAt(t);
    return this.score.whole.some(([a, z]) => count >= a - 0.5 && count < z);
  }

  /** Writes how she stands at second `t` of the song into `out`; false when she has nothing to dance. */
  at(t, out, k = 1) {
    const { score, wish } = this;
    if (!score) return false;
    const count = this.countAt(t);
    const { slots } = score;
    let i = this.slot;
    if (i < 0 || slots[i]?.from > count) i = 0;
    while (i < slots.length - 1 && slots[i + 1].from <= count) i++;
    this.slot = i;
    const slot = slots[i], next = slots[i + 1];
    if (!slot) return false;
    const { busy } = score; // what she does then she does alone, and they need a bar to go home
    this.many = count >= score.comes - 2 && !(busy && count > busy[0] - BAR && count < busy[1]) ? score.dancers : 1;
    // half a count before the one she is already on her way into the next move
    const wished = wish && count >= wish.from - 0.5;
    const over = !wished && next ? clamp((count - next.from) * 2 + 1, 0, 1) : 0;
    const shown = over > 0 && next.limbs ? next : slot; // they grow on the way there, and are whole on count one
    this.limbs = wished ? this.asked : shown.limbs;
    this.hands = wished ? null : shown.hands ?? null;
    this.fingers = !wished && shown.move?.fingers ? fold(shown.move, count - shown.from + (shown.skip ?? 0), this.tips) : null;
    if (wished) {
      const n = Math.floor((count - wish.from) / wish.phrase), into = count - wish.from - n * wish.phrase;
      this.turn(wish.moves[mod(n, wish.moves.length)], into, n & 1, out);
      const over = clamp((into - wish.phrase) * 2 + 1, 0, 1);
      if (n < 0) this.blend(out, this.slotPose(slot, count, this.b), 1 - over);
      else if (over > 0 && wish.moves.length > 1) this.blend(out, this.turn(wish.moves[mod(n + 1, wish.moves.length)], 0, (n + 1) & 1, this.b), over);
      this.scale += (1 - this.scale) * 0.06;
    } else {
      this.slotPose(slot, count, out);
      if (over > 0) this.blend(out, this.slotPose(next, count, this.b), over);
      this.scale += (shown.scale - this.scale) * (shown.move ? 0.3 : 0.06);
    }
    this.last = t;
    const gone = t < this.since ? 1 : clamp((t - this.since) / 0.5, 0, 1); // before it: he went back in the song
    if (gone < 1) this.blend(out, this.held, 1 - gone);
    this.b.set(out);
    const by = this.scale * k;
    for (let c = 0; c < SIZE; c++) out[c] = REST[c] + (out[c] - REST[c]) * by;
    return true;
  }

  slotPose(slot, count, out) {
    return this.turn(slot.move ?? this.repertoire.move(slot.name), count - slot.from + (slot.skip ?? 0), slot.mirrored, out);
  }

  /** A short move is danced to one side and to the other until its phrase is over; on its last half count she is already on her way
   *  to where the other side begins. */
  turn(move, into, mirrored, out) {
    if (!move) return out.set(REST), out;
    this.now = move.name;
    const { counts } = move;
    const round = Math.max(0, Math.floor(into / counts)), at = into - round * counts;
    const side = (n) => (!move.even && ((n >> (counts < 3 ? 1 : 0)) & 1) === 1) !== !!mirrored;
    sample(move, at, side(round), out);
    const over = (at - counts) * 2 + 1;
    if (over > 0 && side(round + 1) !== side(round)) this.blend(out, sample(move, 0, side(round + 1), this.c), Math.min(1, over));
    return out;
  }

  blend(out, other, w) {
    const k = w * w * (3 - 2 * w);
    for (let c = 0; c < SIZE; c++) out[c] += (other[c] - out[c]) * k;
  }
}
const mod = (n, m) => (m ? ((n % m) + m) % m : 0);
