// The parts of a rehearsal (rehearse.mjs): what the page is told, a clock that goes from picture to picture, what is read off every picture, and how the
// four screens become one file of measurements for dance_review.compare() and editions.review().
//
// Everything comes from Take.rehearsal(), so from what was drawn. The package is only used to tell which of two screens that disagree is farther from it:
// that one is written, and so no screen hides the fault of another. The feet are written of every screen, for whether they stand or slide is told by many frames
// of the same one. What no screen has shown is null and named in `gaps`; it is never filled in.
import { createHash } from 'crypto';

export const FPS = 30;
export const PARTS = ['head', 'torso', 'hands', 'feet', 'fingers', 'face']; // the landmarks of dance_review.py
const EPS = 1e-4; // s behind the beginning of a frame, so that no rounding puts a moment into the one before
const PIECE = 1 << 18; // characters, as in performance.py
// When a foot stands, as formation.py says it of the reference: it stays for so many frames within so many standing heights. And it has to be on the floor.
const STILL = 6, STAYS = 0.014, LOW = 0.05;

const must = (ok, what) => {
  if (!ok) throw new Error(what);
};

// ---------------------------------------------------------------- what the page is told

/** The messages of a recorded stage with this package in place of whatever group it had. Only what belongs to the song goes to the page, without its sound and its cover. */
export function staged(rows, pack) {
  const music = rows.filter((m) => m?.type === 'data' && m.key === 'music').map((m) => m.value);
  must(music.length, 'the stage has no music');
  const { url, cover, ensemble, troupe, ...song } = Object.assign({}, ...music);
  must(music.every((m) => m.id === pack.recording), `the stage is not one of the recording ${pack.recording}`);
  must(song.beats?.beats?.length, 'the music of the stage was not measured');
  const long = song.duration ?? song.beats.duration;
  must(Math.abs(long - pack.frames / FPS) <= 1, `the stage is ${long} s long, the package ${pack.frames / FPS} s`);
  const spaces = rows.filter((m) => m?.type === 'data' && m.key === 'space');
  must(spaces.length && spaces.every((m) => m.value.id === pack.recording && m.value.scenes?.length), 'the stage has no scenes for this recording');
  const text = JSON.stringify(pack), mark = createHash('sha1').update(text).digest('hex').slice(0, 16);
  const pieces = Array.from({ length: Math.ceil(text.length / PIECE) }, (_, n) => text.slice(n * PIECE, (n + 1) * PIECE));
  const first = rows.findIndex((m) => m?.type === 'data' && m.key === 'music');
  const glyphs = (m) => m?.type === 'data' && m.key?.startsWith('glyphs');
  return [
    ...pieces.map((piece, n) => ({ type: 'data', key: `troupe ${n}`, value: { mark, n, of: pieces.length, text: piece } })),
    { type: 'data', key: 'music', value: { ...song, troupe: mark } },
    ...rows.filter((m, k) => glyphs(m) || (k > first && (m?.type === 'cue' || m?.type === 'dance' || (m?.type === 'data' && /^(space|taste)$/.test(m.key))))),
  ];
}

// ---------------------------------------------------------------- in the page

/** Runs before the page does. Until hold() time goes on by itself; from then on only with tick(), and chance is the same every time. */
export function clock() {
  const [ask, now] = [requestAnimationFrame.bind(window), performance.now.bind(performance)];
  const due = new Map();
  let [serial, at] = [0, null];
  const run = (t) => {
    for (const k of [...due.keys()]) {
      const f = due.get(k);
      due.delete(k);
      f?.(t);
    }
  };
  const pump = (t) => {
    if (at !== null) return;
    ask(pump);
    run(t);
  };
  ask(pump);
  window.requestAnimationFrame = (f) => (due.set(++serial, f), serial);
  window.cancelAnimationFrame = (k) => void due.delete(k);
  performance.now = () => at ?? now();
  window.__clock = {
    hold(ms) {
      at = ms;
      let seed = 1;
      Math.random = () => {
        seed = (seed + 0x6d2b79f5) | 0;
        let x = Math.imul(seed ^ (seed >>> 15), 1 | seed);
        x = (x + Math.imul(x ^ (x >>> 7), 61 | x)) ^ x;
        return ((x ^ (x >>> 14)) >>> 0) / 4294967296;
      };
    },
    tick(ms) {
      at = ms;
      run(ms);
    },
  };
}

/** Runs in the page once the group stands: makes window.__rehearsal {begin(), run(from, till)}. */
export async function watch([FPS, EPS]) {
  const [{ meets }, { moved }] = await Promise.all(['/forms.js', '/space.js'].map((f) => import(new URL(f, location.href).href)));
  const { take } = __stage, { gl } = take.space;
  const STEP = 1000 / FPS;
  const HELD = 1e6; // ms, later than any page has been open: she breathes by this clock, so it begins at the same number every time
  const SETTLE = 60; // pictures before the song begins, until every spring is at rest
  const BUILD = 60000; // ms that a scene may take to be built
  const SHORT = 0.97; // of the way to somebody: a thing that begins behind that does not stand before him
  let zero = 0;

  const rest = () => new Promise((ok) => { // the messages of the worker and of the timers come in between
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => (port1.close(), ok());
    port2.postMessage(0);
  });
  const mine = new WeakSet();
  /** What the page moves by itself, such as the cover before a song, keeps to the same clock. */
  const tick = (ms) => {
    for (const a of document.getAnimations()) {
      const end = a.effect?.getComputedTiming().endTime;
      if (!Number.isFinite(end) || a.playState === 'finished' || (a.playState === 'paused' && !mine.has(a))) continue;
      if (!mine.has(a)) a.pause();
      mine.add(a);
      const at = (a.currentTime ?? 0) + STEP;
      if (at >= end) a.finish();
      else a.currentTime = at;
    }
    __clock.tick(ms);
    gl.finish();
  };

  /** The song waits until the scenes stand that can be seen now: on a phone they had all the time before. */
  const built = async (t) => {
    const { way, sets } = take, s = way.scene(t);
    const near = [s, s.end - t < 3 && way.scenes[s.k + 1], t - s.t < 3 && way.scenes[s.k - 1]].filter(Boolean);
    const began = Date.now();
    while (near.some((q) => !sets.get(q)?.shaped)) {
      if (Date.now() - began > BUILD) return false;
      take.furnish(t);
      take.upload(t);
      await new Promise((ok) => setTimeout(ok, 4));
    }
    return true;
  };

  const motion = new Float32Array(16);
  /** The things of a place as boxes, where they are in this picture. The worker made them of the same things as the triangles (Take.witness); what moves is moved as it was drawn. */
  const standing = ({ stones, pieces }, { time, pulse }) => stones.flatMap((b) => {
    const piece = pieces[b.id];
    if (!piece) return []; // it has no triangles, so nothing of it was drawn
    if (!piece.moves) return [b];
    const m = moved(piece.moves, time, pulse, motion);
    const turned = (v) => [0, 1, 2].map((c) => m[c] * v[0] + m[4 + c] * v[1] + m[8 + c] * v[2]);
    const [x, y, z] = turned([b.x, b.y, b.z]).map((v, c) => v + m[12 + c]);
    const k = Math.hypot(m[0], m[1], m[2]); // what grows does so alike in all directions
    const [ax, ay, az] = [b.ax, b.ay, b.az].map((a) => turned(a).map((v) => v / k));
    return [{ x, y, z, ax, ay, az, hx: b.hx * k, hy: b.hy * k, hz: b.hz * k }];
  });

  /** Everything of the page that lies over the song, and the lines that are sung, as [left, top, right, bottom]. */
  const walls = () => {
    const out = [];
    const look = (e) => {
      const c = getComputedStyle(e);
      if (c.display === 'none' || c.visibility === 'hidden' || c.opacity < 0.2) return;
      const bare = /^transparent$|[,/] 0\)$/.test(c.backgroundColor) && c.backgroundImage === 'none' && (c.backdropFilter ?? 'none') === 'none';
      if (bare && e.children.length && !(e instanceof SVGElement)) return void [...e.children].forEach(look);
      const { left, top, right, bottom } = e.getBoundingClientRect();
      if (right <= left || bottom <= top || (bare && !e.textContent.trim() && !/^(img|svg|canvas|video|iframe)$/i.test(e.tagName))) return;
      out.push([left, top, right, bottom]);
    };
    for (const e of [...document.body.children, ...document.querySelectorAll('#stage .cue')]) if (e.id !== 'stage') look(e);
    const { verses, filmed, w, h } = take;
    for (const q of verses.sheets) {
      if (!q.board.held || !q.shown || !q.ink) continue;
      const all = [...q.type.lines.values()].flatMap((l) => l.words.map((v) => v.box)); // with the Korean under it
      const ink = { x0: Math.min(...all.map((b) => b.x0)), x1: Math.max(...all.map((b) => b.x1)), y0: Math.min(...all.map((b) => b.y0)), y1: Math.max(...all.map((b) => b.y1)) };
      out.push(verses.boxOf({ ink, model: q.model, bend: q.bend }, filmed, w, h));
    }
    return out;
  };
  /** A line that is sung but not drawn: nobody could tell whom it would have covered. */
  const unread = (t) => {
    if (take.plan.away?.includes('letters')) return null;
    const b = take.held.find((q) => t >= q.t0 && t < Math.min(q.t1, q.till) && !take.verses.sheets.some((s) => s.board === q && s.shown && s.ink));
    return b ? `line ${b.n} is sung and not drawn` : null;
  };

  const num = (v) => Math.round(v * 1e5) / 1e5;
  /** One picture as numbers: {camera: [yaw, elevation, roll, range, aim x, y, z], shot, cast: [null: off | {root} : in no picture | {root, bones, feet, wave, framing, clear, focus}]}. */
  const read = (r) => {
    const { troupe, filmed, w, h } = take, { tx, ty, shift } = take.space.lens;
    const { cam: { eye, look, up }, right } = filmed, { floor } = troupe.stage;
    const over = walls(), stones = standing(filmed.place, take.space);
    const drawn = r.cast.map((q, k) => q.seen && { far: troupe.parts[k].card.far, circles: Object.values(q.screen) }).filter(Boolean);
    /** Whether the place itself hides a point of the picture that is so far away: a thing before it, or the ground. */
    const buried = ([x, y], far) => {
      const [i, j] = [((2 * x) / w - 1) * tx, (1 - (2 * y) / h - shift) * ty];
      const to = look.map((v, c) => (v + right[c] * i + up[c] * j) * far);
      const under = (u, more) => eye[1] + to[1] * u < floor(eye[0] + to[0] * u, eye[2] + to[2] * u) - more;
      return under(1, 0.05) || [0.25, 0.5, 0.75, 0.9].some((u) => under(u, 0.02)) || stones.some((b) => meets(b, ...eye, to[0] * SHORT, to[1] * SHORT, to[2] * SHORT) < 1);
    };
    const cast = r.cast.map((p, i) => {
      if (!p.on) return null;
      const root = p.root.map(num);
      if (!p.seen) return { root };
      const part = troupe.parts[i], { at } = part.v.body, { screen: s, fingers, pose, view } = p, { head } = s;
      const before = drawn.filter((q) => q.far < part.card.far).flatMap((q) => q.circles);
      /** How far the middle half of a circle is from everything that hides it, in points; below 0 it is hidden. `side`: of the hand that it belongs to. */
      const clear = (circle, side, ray = circle) => {
        const [x, y, size] = circle;
        let most = Math.min(x, w - x, y, h - y);
        for (const [a, b, c, d] of over) {
          const [dx, dy] = [Math.max(a - x, x - c), Math.max(b - y, y - d)];
          most = Math.min(most, Math.hypot(Math.max(dx, 0), Math.max(dy, 0)) + Math.min(Math.max(dx, dy), 0));
        }
        for (const [a, b, c] of before) most = Math.min(most, Math.hypot(x - a, y - b) - c);
        if (side && at[`tip${side}`].z < 0) most = Math.min(most, Math.hypot(x - head[0], y - head[1]) - head[2]); // behind its own body
        if (buried(ray, part.far)) most = Math.min(most, 0);
        return most - size / 2;
      };
      const least = (...all) => num(Math.min(...all));
      const front = pose[6] * Math.cos(view) - pose[4] * Math.sin(view); // of the direction of the face, towards the lens
      const all = [...Object.values(s), ...fingers.L, ...fingers.R].filter((c) => c[2] > 0);
      const [x0, y0] = [0, 1].map((c) => Math.min(...all.map((q) => q[c] - q[2]))), [x1, y1] = [0, 1].map((c) => Math.max(...all.map((q) => q[c] + q[2])));
      return {
        root, bones: pose.slice(4).map(num), feet: p.feet.map((f) => f.map(num)), wave: p.wave.map(num),
        framing: [(x0 + x1) / 2 / w, (y0 + y1) / 2 / h, (y1 - y0) / h].map(num),
        clear: {
          head: least(clear(head)), torso: least(clear(s.chest), clear(s.hips)),
          hands: least(...['L', 'R'].flatMap((k) => [clear(s[`hand${k}`], k), clear(s[`tip${k}`], k)])),
          feet: least(...['L', 'R'].flatMap((k) => [clear(s[`foot${k}`]), clear(s[`toe${k}`])])),
          fingers: least(...['L', 'R'].flatMap((k) => fingers[k].map((c) => clear(c, k, s[`tip${k}`])))),
          face: least(clear([head[0], head[1], head[2] * 0.7]), front * head[2]),
        },
        focus: head[0] > 0 && head[0] < w && head[1] > 0 && head[1] < h,
      };
    });
    const { yaw, elevation, roll, range, aim, shot } = r.camera;
    return { camera: [yaw, elevation, roll, range, ...aim].map(num), shot, cast };
  };

  window.__rehearsal = {
    /** Stops the time and lets everybody come to rest before the first frame. */
    async begin() {
      velody.receive({ type: 'heat', status: 3 }); // the page itself then draws thirty pictures a second
      __clock.hold(HELD);
      player.to(EPS - 1 / FPS, false);
      for (let k = 1; k <= SETTLE; k++) {
        tick((zero = HELD + k * STEP));
        await rest();
      }
      player.to(EPS - 1 / FPS, true);
    },
    /** Plays the frames one after the other, never winding: {out, missing?: {frame, why}}. */
    async run(from, till) {
      const out = [];
      for (let f = from; f < till; f++) {
        const t = f / FPS + EPS;
        if (!(await built(t))) return { out, missing: { frame: f, why: 'its scene was not built' } };
        tick(zero + (f + 1) * STEP);
        const r = take.rehearsal();
        const why = gl.isContextLost() ? 'the graphics card is lost' : r.why ?? (r.frame !== f || Math.abs(r.t - t) > 1e-3 ? 'nothing was drawn' : !take.filmed.place.stones ? 'nobody kept what stands in its scene' : unread(t));
        if (why) return { out, missing: { frame: f, why } };
        out.push(read(r));
        await rest();
      }
      return { out };
    },
  };
}
export const WATCHED = [FPS, EPS];

// ---------------------------------------------------------------- what becomes of it

/** When a foot stands: `way` has its [x, height, z] in every frame, or null; `shot` the number of the shot. Low it has to be in all of the frames,
 *  but where it is, is only compared within a shot: over a cut it may have been put elsewhere and still stands. */
export function contact(way, shot = []) {
  const out = way.map(() => false);
  let low = 0; // frames in a row
  for (let f = 0; f < way.length; f++) {
    low = way[f] && Math.abs(way[f][1]) <= LOW ? low + 1 : 0;
    if (low < STILL) continue;
    const a = f - STILL + 1;
    let from = a, still = true;
    for (let k = a + 1; still && k <= f; k++) {
      if (shot[k] !== shot[k - 1]) from = k;
      for (let q = from; still && q < k; q++) still = Math.abs(way[k][0] - way[q][0]) <= STAYS && Math.abs(way[k][2] - way[q][2]) <= STAYS;
    }
    if (still) out.fill(true, a, f + 1);
  }
  return out;
}

const turned = (a) => Math.abs(a - 360 * Math.round(a / 360));
/** Frames in a row for which something holds, half open. */
function runs(flags) {
  const out = [];
  flags.forEach((on, f) => {
    if (!on) return;
    if (out.at(-1)?.[1] === f) out.at(-1)[1]++;
    else out.push([f, f + 1]);
  });
  return out;
}

export class Rehearsal {
  /** `n`: the frames that are measured; `shown`: the members whose picture the review asks for. */
  constructor(pack, n, shown) {
    Object.assign(this, { pack, n, shown, seen: {}, views: {} });
    const none = () => Array(n).fill(null), least = () => new Float64Array(n).fill(-1);
    this.camera = { row: none(), shot: none(), off: least() };
    // `feet`: of every screen its own, [left, right] or null in every frame: one that slides here cannot be told from where it stands there
    this.actors = pack.members.map((m) => ({ id: m.id, table: new Int8Array(Buffer.from(m.table, 'base64')), root: none(), bones: none(), wave: none(), feet: {}, focus: Array(n).fill(true),
      off: { root: least(), bones: least() } }));
  }

  /** One picture of one screen. Of what several screens show the one is kept that is farthest from the package; the feet are kept of all of them. */
  add(view, f, { camera, shot, cast }) {
    must(f === (this.seen[view] ?? 0) && f < this.n, `${view}: frame ${f} is out of order`);
    this.seen[view] = f + 1;
    const worse = (off, value) => {
      must(Number.isFinite(value), `${view}, frame ${f}: a measurement is no number`);
      return value > off[f] && ((off[f] = value), true);
    };
    const { rail, aim } = this.pack.camera;
    const away = Math.max(...[0, 1, 2].map((k) => turned(camera[k] - rail[f][k]) / 0.5), Math.abs(camera[3] / rail[f][3] - 1) / 0.01, Math.hypot(...aim[f].map((v, k) => v - camera[4 + k])) / 0.02);
    if (worse(this.camera.off, away)) [this.camera.row[f], this.camera.shot[f]] = [camera, shot];
    this.actors.forEach((a, i) => {
      const p = cast[i];
      if (this.shown.has(a.id)) {
        const to = ((this.views[view] ??= {})[a.id] ??= { framing: [], clearance: Object.fromEntries(PARTS.map((k) => [k, []])) });
        to.framing.push(p?.framing ?? [0, 0, 0]); // no height: it is not in the picture
        for (const k of PARTS) to.clearance[k].push(p?.clear?.[k] ?? -1);
      }
      a.focus[f] &&= !!p?.focus;
      const feet = ((a.feet[view] ??= Array(this.n).fill(null))[f] = p?.feet ?? null);
      must(!feet || feet.every((foot) => foot.every(Number.isFinite)), `${view}, frame ${f}: a foot is nowhere`);
      if (!p) return;
      const plan = this.pack.members[i].root[f];
      if (worse(a.off.root, Math.hypot(p.root[0] - plan[0], p.root[1] - plan[1]))) a.root[f] = p.root;
      if (!p.bones) return;
      const size = p.bones.length + 4;
      let least = 1;
      for (let k = 0; k < p.bones.length; k += 3) {
        const [x, y, z] = p.bones.slice(k, k + 3), [u, v, w] = a.table.subarray(f * size + 4 + k, f * size + 7 + k);
        least = Math.min(least, (x * u + y * v + z * w) / (Math.hypot(x, y, z) * Math.hypot(u, v, w)));
      }
      if (worse(a.off.bones, Math.max(0, 1 - least))) [a.bones[f], a.wave[f]] = [p.bones, p.wave];
    });
  }

  /** What rendered.json has to say, without the digests. `sections`: those of the reference, to name the gestures that nobody has seen. */
  finish(views, sections) {
    const { pack, n, camera } = this;
    for (const v of views) must(this.seen[v] === n, `${v}: ${this.seen[v] ?? 0} of ${n} frames`);
    const cuts = [0]; // the page counts the shots, the package numbers them
    for (let f = 1; f < pack.frames; f++) if (pack.camera.shot[f] !== pack.camera.shot[f - 1]) cuts.push(f);
    const shot = camera.shot.map((k) => pack.camera.shot[cuts[k]]);
    const gaps = [];
    const actors = Object.fromEntries(this.actors.map((a, i) => {
      const on = a.root.map(Boolean), lost = a.bones.map((b, f) => on[f] && !b);
      for (const [from, till] of runs(lost)) {
        const gestures = sections.flatMap((s) => s.gestures).filter((g) => g.member === a.id && g.from < till && from < g.till).map(({ kind, from: lo, till: hi }) => ({ kind, from: lo, till: hi }));
        gaps.push({ member: a.id, from, till, why: 'on stage, but in none of the pictures', gestures });
      }
      const nothing = (size) => Array(size).fill(0); // who is off has no pose, and nobody reads it
      /** Its feet on one screen. Where it was not in that picture, `seen` is false and the numbers mean nothing. */
      const screen = (v) => {
        const way = a.feet[v], [left, right] = [0, 1].map((k) => contact(way.map((p) => p && p[k]), shot));
        return { seen: way.map(Boolean), feet: way.map((p) => p ?? [nothing(3), nothing(3)]), planted: left.map((l, f) => [l, right[f]]) };
      };
      return [a.id, {
        track: on.map((v) => (v ? i + 1 : 0)), root: a.root.map((v) => v ?? nothing(2)),
        bones: a.bones.map((b, f) => (on[f] ? b && Array.from({ length: b.length / 3 }, (_, k) => b.slice(k * 3, k * 3 + 3)) : Array.from({ length: (a.table.length / pack.frames - 4) / 3 }, () => nothing(3)))),
        wave: a.wave.map((v, f) => (on[f] ? v : nothing(4))), views: Object.fromEntries(views.map((v) => [v, screen(v)])),
      }];
    }));
    return {
      recording: pack.recording, edition: pack.edition, frames: n, members: pack.members.map((m) => m.id), actors,
      camera: { rail: camera.row.map((c) => c.slice(0, 4)), aim: camera.row.map((c) => c.slice(4)), shot,
        focus: Object.fromEntries(this.actors.map((a) => [a.id, a.focus])), views: this.views },
      gaps,
    };
  }
}
