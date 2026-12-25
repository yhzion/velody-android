// What Velody promises as a dancer: her counts land on the beat, moves begin on a one, a hook brings its signature move back, no
// joint tears, a move that a model writes stays within what her body can do, and dancing allocates nothing worth speaking of.
//   node tools/stage/dancetest.mjs [test ...]     (exit code 1 when one fails; WEB=dir tests another copy of the page)
import assert from 'assert';
import fs from 'fs';
import path from 'path';
import { fileURLToPath } from 'url';
const WEB = path.resolve(process.env.WEB || path.join(path.dirname(fileURLToPath(import.meta.url)), '../../backend/stage/web'));
const wanted = process.argv.slice(2);
const { AT, Body, LIMBS, pose, REST, SHADOW, SIZE, WHOLE } = await import(`${WEB}/body.js`);
const { KEYS, read, STEP, table } = await import(`${WEB}/moves.js`);
const { compose, countsOf, Dancer, Repertoire, sample, TIPS } = await import(`${WEB}/dance.js`);
const known = new Repertoire(async (file) => (fs.existsSync(`${WEB}/${file}`) ? JSON.parse(fs.readFileSync(`${WEB}/${file}`)) : null));
await known.ready;

/** A song like the ear measures it: a tempo that breathes a little, sections with their energy, lines where somebody sings. */
export function song({ bpm = 118, metre = 4, bars = 72, first = 2, energies = [0.3, 0.5, 0.75, 0.5, 0.78, 0.7, 0.8, 0.3], silent = [0, 5, 7] } = {}) {
  const beats = [0.4];
  for (let i = 1; i < bars * metre; i++) beats.push(beats[i - 1] + (60 / bpm) * (1 + 0.012 * Math.sin(i / 9)));
  const downbeats = beats.map((_, i) => i).filter((i) => i >= first && (i - first) % metre === 0);
  const per = Math.floor(downbeats.length / energies.length);
  const sections = energies.map((_, k) => (k ? beats[downbeats[k * per]] : 0));
  const duration = beats.at(-1) + 0.5;
  const fps = 10;
  const energy = Array.from({ length: Math.ceil(duration * fps) }, (_, i) => energies[Math.max(0, sections.findLastIndex((s) => s <= i / fps))]);
  const hook = 'love attack one two three four';
  const lyrics = energies.flatMap((e, k) => (silent.includes(k) ? [] : [{ n: k, t: sections[k] + 1, end: sections[k] + 5, text: e > 0.7 ? hook : `verse number ${k} goes its own way` }]));
  return { id: `song-${bpm}`, title: 'A Song', lyrics, beats: { tempo: bpm, beats, downbeats, sections, duration, fps, energy } };
}
/** A learned move that nobody has ever danced. */
const invented = (counts, keys) => {
  const out = new Int8Array((counts * keys + 1) * SIZE);
  for (let i = 0; i <= counts * keys; i++) {
    const c = i / keys, p = pose({ handL: [-0.6, -0.7 * Math.cos(Math.PI * c / 2), 0.2], handR: [0.8, 0.5 * Math.sin(Math.PI * c / 2), 0.1], hips: [12 * Math.cos(Math.PI * c), 10, 0] });
    p.forEach((v, k) => { out[i * SIZE + k] = Math.max(-127, Math.min(127, Math.round(v / STEP[k]))); });
  }
  return Buffer.from(out.buffer).toString('base64');
};
/** The hands to it: the index of her right hand bends from count to count, all else is stretched. */
const bending = (counts, keys) => {
  const out = new Uint8Array((counts * keys + 1) * 2 * TIPS).fill(9);
  for (let i = 0; i <= counts * keys; i++) {
    out[i * 2 * TIPS + 5] = out[i * 2 * TIPS + TIPS + 5] = 0;
    out[i * 2 * TIPS + TIPS + 1] = Math.floor(i / keys) % 2 ? 0 : 9;
  }
  return Buffer.from(out.buffer).toString('base64');
};
const pct = (list, p) => [...list].sort((a, b) => a - b)[Math.min(list.length - 1, Math.floor(list.length * p))];
const apart = (a, b) => { let s = 0; for (let i = 4; i < SIZE; i++) s += (a[i] - b[i]) ** 2; return Math.sqrt(s); };

/** Dances a song at 60 pictures a second and calls `see(t, dancer, body)`. */
export function dance(music, plan, see, { from = 0, to = music.beats.duration, dancer = new Dancer(known) } = {}) {
  dancer.learn(music, plan);
  while (dancer.queue.length) dancer.prepare();
  const body = new Body(), under = REST.slice();
  for (let t = from; t < to; t += 1 / 60) {
    dancer.at(t, under);
    body.aim(under, null);
    body.move(1 / 120);
    body.move(1 / 120);
    body.solve();
    see?.(t, dancer, body, under);
  }
  return dancer;
}

/** For every beat on which a hit has to land: how much later, in ms, her body has come to that pose (nine tenths of the way). */
export function lateness(music, plan) {
  const track = [];
  const dancer = dance(music, plan, (t, d, body) => track.push([t, body.pose.slice()]));
  const { score } = dancer;
  const out = [];
  const pose = (slot, c) => {
    const p = dancer.turn(known.move(slot.name), c - slot.from, slot.mirrored, new Float32Array(SIZE));
    for (let i = 0; i < SIZE; i++) p[i] = REST[i] + (p[i] - REST[i]) * slot.scale;
    return p;
  };
  for (let c = 1; c < score.total - 1; c++) {
    const beat = score.first + c * score.per;
    const slot = score.slots.findLast((s) => s.from <= c);
    const { text, counts } = known.moves[slot.name];
    if (!Number.isInteger(beat) || c === slot.from || (c - slot.from) % counts === 0 || !/^\d (hit|snap)/.test(text)) continue;
    const want = pose(slot, c), way = apart(pose(slot, c - 0.6), want);
    if (way < 0.6) continue; // she holds still
    const t = music.beats.beats[beat];
    const i = track.findIndex(([s, p]) => s > t - 0.25 && apart(p, want) < way * 0.1);
    if (i < 0 || track[i][0] - t > 0.25) out.push(250);
    else { // between two pictures
      const [s0, d0, s1, d1] = [track[i - 1][0], apart(track[i - 1][1], want), track[i][0], apart(track[i][1], want)];
      out.push((s0 + ((d0 - way * 0.1) / (d0 - d1 || 1)) * (s1 - s0) - t) * 1000);
    }
  }
  return out;
}

const TESTS = {
  'her repertoire: 25 dances and more, 200 moves and more, all of them different': () => {
    const names = Object.keys(known.moves);
    assert(Object.keys(known.styles).length >= 25 && names.length >= 200, `${Object.keys(known.styles).length} dances, ${names.length} moves`);
    const looks = names.map((n) => { // eight looks at the shape of the drop
      const m = known.move(n), body = new Body(), out = [];
      for (let i = 0; i < 8; i++) {
        sample(m, (i / 8) * m.counts, false, body.pose);
        for (let k = 0; k < 6; k++) body.solve();
        out.push(...body.shape.slice(0, 8), body.high * 3, body.angle, body.x / 30, body.y / 30, body.pose[AT.face], body.pose[AT.face + 1], body.pose[AT.face + 2]);
      }
      return out;
    });
    const same = [];
    for (let a = 0; a < names.length; a++) for (let b = 0; b < a; b++) {
      const d = Math.sqrt(looks[a].reduce((s, v, i) => s + (v - looks[b][i]) ** 2, 0) / 8);
      if (d < 0.25) same.push(`${names[a]} = ${names[b]} (${d.toFixed(2)})`);
    }
    assert(!same.length, same.join(', '));
  },
  'a count lands on its beat': () => {
    for (const bpm of [92, 118, 128]) {
      const ms = lateness(song({ bpm }), { styles: ['popping', 'locking'] });
      assert(ms.length > 60, `${ms.length} hits`);
      assert(Math.abs(pct(ms, 0.5)) <= 20 && pct(ms.map(Math.abs), 0.9) <= 50, `${bpm}: median ${pct(ms, 0.5).toFixed(0)} ms, 90% within ${pct(ms.map(Math.abs), 0.9).toFixed(0)} ms`);
    }
  },
  'moves begin on a one, and phrases on the sections of the song': () => {
    for (const metre of [4, 3]) {
      const music = song({ metre, bpm: metre === 3 ? 150 : 118 });
      const s = compose(music, known);
      for (const { from } of s.slots) assert.equal(Math.abs(from % metre), 0, `a move begins on ${from}`);
      if (metre === 3) assert(s.slots.every((x) => known.moves[x.name].counts % 3 === 0 || known.moves[x.name].style !== 'waltz'), 'fours in a waltz');
      for (const p of s.parts.slice(1)) {
        const at = s.slots.map((x) => music.beats.beats[s.first + x.from * s.per]);
        assert(at.some((t) => Math.abs(t - p.start) < 0.05), `nothing begins with the section at ${p.start}`);
      }
    }
  },
  'fast and slow songs are danced at a pace one can dance': () => {
    for (const bpm of [55, 64, 92, 128, 158, 176]) {
      const c = countsOf(song({ bpm }).beats);
      const pace = bpm / c.per;
      assert(pace >= 62 && pace <= 160, `${bpm} -> ${pace} counts a minute`);
    }
  },
  'every hook brings the signature move back; the parts without words are danced hardest; it ends with a pose': () => {
    const s = compose(song(), known, { hook: ['heart-point', 'shoulder-pops'], final: 'diva-pose' });
    const hooks = s.parts.filter((p) => p.is === 'hook');
    assert(hooks.length >= 2, 'no hooks found');
    for (const p of hooks) {
      const first = s.slots.find((x) => x.from >= Math.round((s.parts.indexOf(p) ? s.slots.find((y) => y.is === 'hook' && y.name === 'heart-point').from : 0)) && x.is === 'hook');
      assert.equal(first.name, 'heart-point');
    }
    const firsts = s.slots.filter((x, i) => x.is === 'hook' && s.slots[i - 1]?.is !== 'hook').map((x) => x.name);
    assert(firsts.length >= 2 && firsts.every((n) => n === 'heart-point'), firsts.join());
    const energy = (is) => { const l = s.slots.filter((x) => x.is === is).map((x) => known.moves[x.name].energy); return l.reduce((a, b) => a + b, 0) / l.length; };
    assert(energy('break') > energy('verse') + 0.5, `break ${energy('break')}, verse ${energy('verse')}`);
    assert.equal(s.slots.at(-1).name, 'diva-pose');
  },
  'neighbours differ, and a song uses many moves': () => {
    const s = compose(song(), known, { styles: ['hiphop', 'kpop'] });
    for (let i = 1; i < s.slots.length; i++) assert(s.slots[i].name !== s.slots[i - 1].name, `${s.slots[i].name} twice at ${s.slots[i].from}`);
    assert(new Set(s.slots.map((x) => x.name)).size >= 9);
  },
  'nothing tears: from one move to the next, when the plan changes, and when a cue asks for something else': () => {
    const music = song();
    const dancer = new Dancer(known);
    let last = null;
    let worst = [0, ''];
    let n = 0;
    dance(music, { styles: ['breaking', 'ballet'] }, (t, d, body, under) => {
      n++;
      if (n === 1500) d.learn(music, { styles: ['headbang'] });
      if (n === 2200) d.ask('disco, 4 hit | 0 hips-40,45 side-60 | 2 turn360 lift45 hips40,0', t);
      if (n === 3100) d.ask(null);
      if (last) for (const k of ['x', 'y', 'angle', 'high', 'wide']) {
        const jump = Math.abs(body[k] - last[k]) / (k === 'x' || k === 'y' ? 60 : 1);
        if (jump > worst[0]) worst = [jump, `${k} at ${t.toFixed(2)} in ${d.now}`];
      }
      last = { x: body.x, y: body.y, angle: body.angle, high: body.high, wide: body.wide };
    }, { dancer });
    assert(worst[0] < 0.55, `${worst[0].toFixed(2)} radii or radians in one picture: ${worst[1]}`);
  },
  'nothing tears in any of the dances': () => {
    const bad = [];
    for (const style of Object.keys(known.styles)) {
      let last = null, worst = [0, ''];
      dance(song({ bars: 40 }), { styles: [style] }, (t, d, body) => {
        const now = [body.x / 60, body.y / 60, body.angle, body.high, body.wide];
        last?.forEach((v, i) => { if (Math.abs(now[i] - v) > worst[0]) worst = [Math.abs(now[i] - v), `${'x y angle high wide'.split(' ')[i]} in ${d.now}`]; });
        last = now;
      });
      if (worst[0] > 0.31) bad.push(`${style}: ${worst[0].toFixed(2)} ${worst[1]}`);
    }
    assert(!bad.length, bad.join('; '));
  },
  'a move goes on to its other side without a jump': () => {
    const d = new Dancer(known), a = new Float32Array(SIZE), b = new Float32Array(SIZE);
    for (const name of Object.keys(known.moves)) {
      const m = known.move(name);
      for (let round = 1; round <= 3; round++) {
        d.turn(m, round * m.counts - 1e-4, false, a);
        d.turn(m, round * m.counts + 1e-4, false, b);
        assert(apart(a, b) < 0.05, `${name}: ${apart(a, b).toFixed(2)} after ${round} rounds`);
      }
    }
  },
  'a move that a model writes says nothing her body cannot do': () => {
    const m = read('8 flip hit bounce99 | 0 hips-900,400 side-14 explode9 | 1 lift999 turn99999 | zz | 2 B.5,-.8 <script> | 77 hips1,1');
    assert(m && m.keys.length === 3 && m.flip && m.ease === 'hit');
    assert(Math.abs(m.keys[0][1].hips[0]) <= 60 && m.keys[1][1].lift <= 45 && m.bounce[0] <= 14);
    const data = table(m);
    assert.equal(data.length, (8 * KEYS + 1) * SIZE);
    assert.equal(read('dance wildly'), null);
    assert.equal(read(''), null);
  },
  'a cue: a style, a move some times over, an own one; and nonsense changes nothing': () => {
    const music = song();
    const d = dance(music, {}, null, { to: 1 });
    d.ask('heart-point x2, 4 hit | 0 hips-10,0 | 2 hips10,0, jack', 20);
    assert.deepEqual(d.wish.moves.map((m) => m.name.split(' ')[0]), ['heart-point', 'heart-point', 'own', 'jack']);
    assert.equal(d.wish.from % 4, 0);
    const now = d.wish;
    d.ask('polonaise', 21);
    assert.equal(d.wish, now);
    d.ask('disco', 21);
    assert(d.wish.moves.length >= 4);
  },
  'the next song, a shorter one, is danced like the first, and so is a place he goes back to': () => {
    const long = { ...song(), id: 'long' }, short = { ...song({ bars: 24, bpm: 100 }), id: 'short' };
    const alone = [], after = [];
    dance(short, undefined, (t, d, body, under) => alone.push(under.slice()), { to: 20 });
    const dancer = dance(long, undefined, null, { from: 100, to: 120 });
    dancer.learn(long, { styles: ['disco'] }); // another plan comes in the middle of it
    dance(long, { styles: ['disco'] }, null, { from: 120, to: 121, dancer });
    const back = [];
    dance(long, { styles: ['disco'] }, null, { from: 121, to: 121.1, dancer });
    for (const t of [10, 10.5, 11]) { const out = REST.slice(); dancer.at(t, out); back.push(out); }
    assert(apart(back[0], back[1]) + apart(back[1], back[2]) > 0.3, 'she stands still after going back');
    dancer.forget();
    dance(short, undefined, (t, d, body, under) => after.push(under.slice()), { to: 20, dancer });
    const far = Math.max(...after.slice(120).map((p, i) => apart(p, alone[i + 120])));
    assert(far < 0.2, `${far} from how she dances it alone`);
  },
  'no move is seen so often in a song that one tires of it, and none twice running': () => {
    for (const style of ['kpop', 'hiphop', 'house', 'contemporary', 'disco']) for (const plan of [{ styles: [style, 'jazz'] }, { styles: [style, 'jazz'], hook: known.show[style].slice(0, 1), sections: { 1: known.show[style].slice(1, 2), 2: known.show[style].slice(1, 2) } }]) {
      const { slots, total } = compose({ ...song(), id: style }, known, plan);
      const counts = {};
      slots.forEach((s, i) => {
        counts[s.name] = (counts[s.name] ?? 0) + s.counts;
        assert(i === 0 || s.name !== slots[i - 1].name, `${style}: ${s.name} twice running`);
      });
      const [name, most] = Object.entries(counts).sort((a, b) => b[1] - a[1])[0];
      assert(most / total <= 0.25, `${style}: ${name} takes ${(100 * most / total).toFixed(0)} % of the song`);
    }
  },
  'the point of a song: on its very counts, with its own hands, and nowhere else': () => {
    const music = song(), b = music.beats.beats;
    const point = { name: 'made up', kind: 'real', counts: 8, keys: 8, says: '', hands: ['vee', 'soft'], at: [b[2 + 65], b[2 + 130]], table: invented(8, 8) }; // 65: not on a one of the bars
    const { slots, total } = compose(music, known, { styles: ['kpop'], point });
    const points = slots.filter((s) => s.is === 'point');
    assert.deepEqual(points.map((s) => [s.from, s.counts]), [[65, 8], [130, 8]]);
    assert(slots.every((s) => s.is === 'point' ? s.hands[0] === 'vee' : !s.hands), 'the hands of the point without it');
    let at = slots[0].from;
    for (const s of slots) { assert.equal(s.from, at, 'a gap, or two at once'); at += s.counts; }
    assert(at >= total - 1);
    const seen = [];
    dance(music, { styles: ['kpop'], point }, (t, d) => seen.push([t, d.hands?.[0] === 'vee']), { from: b[60], to: b[80] });
    const first = seen.find((s) => s[1])[0], last = seen.findLast((s) => s[1])[0];
    assert(Math.abs(first - (b[67] - 0.25)) < 0.05 && Math.abs(last - b[75]) < 0.05, `${first} to ${last}, wanted ${b[67]} to ${b[75]}`);
  },
  'a made-up point returns with every hook; a ballad has none': () => {
    const music = song();
    const made = compose(music, known, { styles: ['kpop'], point: { name: 'ring', kind: 'made', text: '8 hit | 0 R.2,-.9 | 4 L.9,-.2', hands: ['soft', 'gun'] } });
    const hooks = made.parts.filter((p) => p.is === 'hook').length;
    assert(made.slots.filter((s) => s.is === 'point').length >= hooks && hooks > 0);
    const none = compose(music, known, { styles: ['kpop'], point: null });
    assert(none.slots.length > 10 && none.slots.every((s) => s.is !== 'point'));
  },
  'the real point may come in the middle of a song: no jump, and never the second half of one': () => {
    const music = song(), b = music.beats.beats;
    const point = { name: 'real', kind: 'real', counts: 8, keys: 8, says: '', at: [b[2 + 64], b[2 + 128]], table: invented(8, 8) };
    const made = { name: 'ring', kind: 'made', text: '8 hit | 0 R.2,-.9 | 4 L.9,-.2' };
    const dancer = new Dancer(known), body = new Body(), under = REST.slice();
    dancer.learn(music, { styles: ['kpop'], point: made });
    let last = null, most = 0, told = false, fell = 0;
    for (let t = b[60]; t < b[82]; t += 1 / 60) {
      if (!told && t > b[69]) { dancer.learn(music, { styles: ['kpop'], point }); told = true; } // three counts into it
      dancer.at(t, under);
      if (last) most = Math.max(most, apart(under, last));
      last = under.slice();
      if (t > b[70] && dancer.now === 'point real') fell++;
      body.aim(under, null);
    }
    assert.equal(fell, 0, 'she fell into the middle of it');
    assert(most < 1.4, `a jump of ${most}`);
    const later = dancer.score.slots.filter((s) => s.name === 'point real').map((s) => s.from);
    assert.deepEqual(later, [128]);
  },
  'a whole dance: on its own counts wherever it was seen, composed moves in the gaps, and joined in the middle without a jump': () => {
    const music = song(), b = music.beats.beats;
    const full = { from: 6, counts: 200, keys: 8, table: invented(200, 8), fingers: bending(200, 8), seen: [[0, 60], [70, 72], [80, 200]] };
    const point = { name: 'real', kind: 'real', counts: 8, keys: 8, says: '', hands: ['soft', 'soft'], at: [b[2 + 20], b[2 + 72], b[2 + 230]], table: invented(8, 8), full, dancers: 5 };
    const score = compose(music, known, { styles: ['kpop'], point });
    const danced = Array.from({ length: score.total }, (_, c) => score.slots.find((s) => s.from <= c && c < s.from + s.counts));
    danced.forEach((s, c) => {
      const whole = (c >= 6 && c < 66) || (c >= 86 && c < 206), again = (c >= 72 && c < 80) || (c >= 230 && c < 238); // the point stands where the whole dance has a gap
      assert.equal(s.name, whole ? 'all of real' : again ? 'point real' : s.name, `count ${c}`);
      assert.equal(!!s.move, whole || again, `a move of the song at ${c}`);
      if (whole) assert.equal(c - s.from + s.skip, c - 6);
    });
    let at = score.slots[0].from;
    for (const s of score.slots) { assert.equal(s.from, at, 'a gap, or two at once'); at += s.counts; }
    const solo = compose(music, known, { styles: ['kpop'], point: { ...point, dancers: 1 } });
    assert.deepEqual(score, solo, 'a group recording must give the same solo choreography');
    const busy = compose({ ...music, along: { from: b[2 + 100], till: b[2 + 120] } }, known, { point });
    assert(busy.slots.every((s) => s.is !== 'point' || s.from >= 120 || s.from + s.counts <= 100), 'she dances it while he is to sing');
    const alone = new Dancer(known);
    alone.learn({ ...music, along: { from: b[2 + 100], till: b[2 + 120] } }, { point });
    assert.deepEqual([90, 100, 110, 124].map((c) => (alone.at(b[2 + c] + 0.01, REST.slice()), !!alone.fingers)), [true, false, false, true], 'the dance gives way to the invitation');

    const dancer = new Dancer(known), under = REST.slice();
    dancer.learn(music, { styles: ['kpop'], point: { ...point, full: undefined, dancers: undefined } });
    let last = null, most = 0, told = false, joined = null;
    for (let t = b[90]; t < b[130]; t += 1 / 60) {
      if (!told && t > b[101]) { dancer.learn(music, { styles: ['kpop'], point }); told = true; }
      dancer.at(t, under);
      if (last) most = Math.max(most, apart(under, last));
      last = under.slice();
      if (dancer.now === 'all of real') joined ??= t;
    }
    assert(joined && joined < b[113], `she waits until ${joined}`);
    assert(most < 1.4, `a jump of ${most}`);
    dancer.ask('disco', b[130]);
    dancer.at(b[142], under);
    assert(dancer.now !== 'all of real' && !dancer.fingers, 'a wish is not heard');
  },
  'five fingers of each hand follow the recording, every joint by itself, or the named shape without one': () => {
    const music = song(), b = music.beats.beats;
    const holding = (left, right) => Buffer.from(Uint8Array.from({ length: 65 * 2 * TIPS }, (_, k) => [...left, ...right][k % (2 * TIPS)]).buffer).toString('base64');
    /** Of thumb to little finger of both hands: how far the tip is from the palm, and how far each joint but the first is turned. */
    const hands = (fingers, count = 2) => {
      const point = { name: 'real', kind: 'real', counts: 8, keys: 8, says: '', hands: ['vee', 'soft'], at: [b[2 + 64]], table: invented(8, 8), fingers };
      const body = new Body(), d = new Dancer(known), under = REST.slice();
      d.learn(music, { point });
      d.at(b[2 + 64 + count] + 0.01, under);
      body.pose.set(under);
      body.grow(WHOLE, 1);
      body.solve();
      for (let i = 0; i < 60; i++) body.project([1, 0, 0, 1], 0, 0, null, 0.016, [[1, 1, 1], [1, 1, 1], [1, 1, 1]], d.hands, d.fingers);
      assert(body.count <= LIMBS);
      return ['L', 'R'].map((side) => {
        const palm = body.at[`tip${side}`], s = body.strokes;
        const parts = Array.from({ length: body.parts }, (_, k) => body.part.slice(k * 8, k * 8 + 8));
        assert.equal(parts.reduce((n, q) => (assert.equal(q[6], n), q[7]), 0), body.count, 'a stroke that is never looked at');
        const [, , , , around, , first, end] = parts.find((q) => q[0] === q[2] && q[1] === q[3] && Math.hypot(q[0] - palm.x, q[1] - palm.y) < 0.01);
        assert.equal(end - first, 15);
        const read = (from, n) => {
          const bones = Array.from({ length: n }, (_, k) => [0, 1, 2].map((c) => s[(first + from + k) * 8 + 4 + c] - s[(first + from + k) * 8 + c]));
          const at = (first + from + n - 1) * 8 + 4;
          assert(Math.hypot(s[at] - palm.x, s[at + 1] - palm.y) + s[at + 3] <= around - SHADOW * palm.s + 0.01, 'a finger reaches farther than it is said to');
          return { tip: Math.hypot(s[at] - palm.x, s[at + 1] - palm.y) / palm.s, turns: bones.slice(1).map((v, k) => Math.acos(Math.min(1, v.reduce((q, x, c) => q + x * bones[k][c], 0) / Math.hypot(...v) / Math.hypot(...bones[k])))) };
        };
        return [read(13, 2), read(10, 3), read(7, 3), read(4, 3), read(1, 3)];
      });
    };
    const open = [9, 9, 9, 9, 9, 0], none = hands(holding(open, open));
    for (let finger = 1; finger < 5; finger++) { // each of the eight long fingers alone
      const one = open.with(finger, 0);
      for (const side of [0, 1]) {
        const is = hands(side ? holding(open, one) : holding(one, open));
        for (const i of [0, 1]) is[i].forEach((f, k) => {
          if (i === side && k === finger) assert(f.tip < none[i][k].tip - 5, `finger ${k} of hand ${i} does not bend`);
          else assert(Math.abs(f.tip - none[i][k].tip) < 1.6, `finger ${k} of hand ${i} goes with finger ${finger} of hand ${side}`);
        });
      }
    }
    const [half] = hands(holding(open.map((v) => v / 2 | 0), open));
    for (const k of [1, 2, 3, 4]) {
      const [middle, last] = half[k].turns;
      assert(middle > last + 0.1 && last > 0.15, `finger ${k} does not bend in its joints: ${half[k].turns}`);
      assert(Math.max(...none[0][k].turns) < 0.05, `finger ${k} is not straight: ${none[0][k].turns}`);
    }
    assert(half[0].turns[0] > 0.3, 'the thumb bends in its joint');
    const [vee, soft] = hands(undefined, 3);
    assert(vee[1].tip > 15 && vee[2].tip > 15 && vee[3].tip < 11 && vee[4].tip < 11 && soft[3].tip > vee[3].tip + 2, 'two fingers make a V');
  },
  'a dance that does not fit the metre of the song gives way to one that does': () => {
    const score = compose(song({ metre: 4 }), known, { styles: ['waltz'] });
    assert(score.slots.length > 10 && !score.styles.includes('waltz'), `${score.styles}: ${score.slots.length}`);
    assert(compose(song({ metre: 3 }), known, { styles: ['waltz'] }).styles.includes('waltz'));
  },
  'a kick bends the knee and extends one rounded foot while the other stays planted': () => {
    const body = new Body();
    body.grow({ legs: 1 }, 1);
    for (const sign of [-1, 1]) {
      const up = sign > 0 ? 'R' : 'L', down = sign > 0 ? 'L' : 'R';
      body.pose.set(pose({ [`foot${up}`]: [0.9 * sign, 0.7, 0.2] }));
      body.solve();
      body.project([1, 0, 0, 1], 0, 0, null, 0.016, [[1, 1, 1], [1, 1, 1], [1, 1, 1]]);
      assert(body.at[`toe${up}`].y < body.at[`toe${down}`].y - 30);
      assert(Math.abs(body.box[3] - 60) < 0.01, 'the standing foot holds the floor');
      const knee = body.at[`knee${down}`];
      assert(knee.y > body.at.hips.y + 30 && knee.y < body.at[`foot${down}`].y - 20);
      assert(body.strokes.some((x, k) => k % 8 === 0 && Math.hypot(x - knee.x, body.strokes[k + 1] - knee.y) < knee.r), 'the knee is painted');
      for (const side of ['L', 'R']) {
        const a = body.at[`foot${side}`], b = body.at[`toe${side}`];
        assert(Math.abs(a.x - b.x) > Math.abs(a.y - b.y) && Math.hypot(a.x - b.x, a.y - b.y) < a.r + b.r);
      }
    }
  },
  'without limbs there is nothing to paint of them; with them hands and feet are where they are said to be': () => {
    const body = new Body();
    body.pose.set(pose({ handR: [0.9, -0.3, 0.1] }));
    body.grow({ armL: 0, armR: 0, legs: 0 }, 1);
    body.solve();
    const colors = [[1, 1, 1], [1, 1, 1], [1, 1, 1]];
    body.project([1, 0, 0, 1], 0, 0, null, 0.016, colors);
    assert.equal(body.count, 0);
    body.grow({ armR: 1 }, 1);
    body.solve();
    body.project([1, 0, 0, 1], 0, 0, null, 0.016, colors);
    assert(body.at.tipR.x > 110 && body.at.tipR.y < 0, 'her palm clears the side of the drop');
    assert(body.box[2] > body.at.tipR.x + body.at.tipR.r, 'fingers extend past the palm');
    assert.equal(body.at.tipL.r, 0);
  },
  'a raised lyric stand leaves the soloist room on either side of a folded screen': async () => {
    const { Way, lens, RATE } = await import(`${WEB}/way.js`);
    const screen = lens(475, 405);
    for (const side of [-1, 1]) {
      const n = RATE * 3;
      const board = { n: 1, verse: 1, t0: 0, read: 3, on: 'stand', x: 8, z: -1.4 * side, facing: Math.PI, pan: 0.14 * side, fit: 0.8, whole: { y0: 1.6, w: 7.2, h: 2.6 } };
      const repeat = (values) => Float64Array.from({ length: n * values.length }, (_, i) => values[i % values.length]);
      const scene = { k: 0, t: 0, n, pad: 0, boards: [board], at: repeat([0, 2, 0]), looks: repeat([1, 0, 0]), ups: repeat([0, 1, 0]), she: repeat([10, 0, -0.4 * side, 0.8, 0]) };
      // The lens pulls out of a miniature. The same fraction of the picture now spans twelve times the distance.
      for (let i = n / 2; i < n; i++) scene.she[i * 5] *= 12;
      const way = Object.assign(Object.create(Way.prototype), { scenes: [scene], points: [[0, 3]], lens: screen, near: repeat([1]) });
      way.solo(scene);
      const stand = way.host(board)[0].parts[0];
      for (const t of [1, 1.5 - 1 / RATE, 1.5, 2]) {
        const [x, y, z, r] = way.read(scene, 'she', t, [], 5);
        assert((side * z - 1.65 * r) / x > (side * board.z + stand.w / 2) / (board.x - stand.d / 2), 'the stand hides her');
        assert((Math.abs(z) + r * 2.8) / x < screen.tx, 'her fingertips leave the frame');
        assert(r / x * 475 / screen.tx > 50 && y === 0, 'she is tiny or floating');
      }
    }
  },
  'the camera can pass behind her without changing the dance, the jump or the standing foot': () => {
    const body = new Body();
    body.grow({ armL: 1, armR: 1, legs: 1 }, 1);
    const step = pose({ handR: [0.95, -0.2, 0.2], footL: [-0.4, 0.6, 0.1], lift: 14 });
    body.pose.set(step);
    for (const a of [0, Math.PI / 2, Math.PI, -Math.PI / 2, 0]) {
      body.view = a;
      body.solve();
      body.project([1, 0, 0, 1], 0, 0, null, 0.016, [[1, 1, 1], [1, 1, 1], [1, 1, 1]]);
      assert.deepEqual(body.pose, step);
      assert(Math.abs(body.box[3] - (60 - 14 * 0.85)) < 0.01);
      assert(Math.abs(body.seen[AT.face + 2] - Math.cos(a)) < 0.01);
      const { tipR, toeL, toeR } = body.at;
      assert(toeL.y < toeR.y - 20);
      if (Math.abs(Math.sin(a)) > 0.9) assert(tipR.z * -Math.sin(a) > 90);
      else assert(tipR.x * Math.cos(a) > 90);
      assert(body.strokes.every(Number.isFinite));
    }
  },
  'at rest she is the round drop she always was': () => {
    const body = new Body();
    assert(Math.abs(body.high - 1) < 0.01 && Math.abs(body.wide - 1) < 0.01 && Math.abs(body.x) + Math.abs(body.y) < 0.5, `${body.high} ${body.wide} ${body.x} ${body.y}`);
    for (let i = 0; i < 4; i++) assert(Math.abs(body.shape[i]) < 0.5 && Math.abs(body.shape[4 + i] - 1) < 0.01, [...body.shape].join());
  },
};
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  let failed = 0;
  for (const [name, test] of Object.entries(TESTS)) {
    if (wanted.length && !wanted.some((w) => name.includes(w))) continue;
    try {
      await test();
      console.log(`ok   ${name}`);
    } catch (e) {
      failed++;
      console.log(`FAIL ${name}\n     ${e.message}`);
    }
  }
  process.exit(failed ? 1 : 0);
}
