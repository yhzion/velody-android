// The surveyor, the mason and the lamplighter of a song's space, beside the page: lays the way (way.js), puts the things of a scene where they belong,
// makes triangles of their forms (forms.js), and then works out for every corner how much light comes to it from the sky, from the lamps and from
// what stands around it.
// In: {lay: what a Way is made of, keep, anew, group}, {screen}, {scene, light}, or {drop: scene}. Out: {way}; {scene, lamps, jumps, stage}; {scene, id, bytes, n, runs, box, moves, lit}
// for every piece, first without and then with its light. `group`: Score.route() of those who dance to the song, null for nobody, left out while they are the same;
// `stage`: where theirs is in the scene, which has been kept free for them, or null. Only for a rehearsal {scene, light, stones: true}: then {scene, shaped} has `stones`, see hiding().
import { clearing, Score, settled } from './ensemble.js';
import { boxes, build, chance, meets, Mesh, placed, STRIDE } from './forms.js';
import { steps } from './obstacles.js';
import { planned, surface, Way } from './way.js';

const PIECE = 9; // things in a piece
const CORNERS = 125000; // of the triangles of a scene, about, and 80 for every box that may stand in the light; what stands there many times gives way
const [BEAMS, PEARLS] = [8, 8]; // beams of light in a scene, and of how many spots one is made
const RAYS = 26;
const FAR = 26; // m a look for light goes
const CELL = 4; // m
const MUCH = 0.9; // light on a corner, from here on it grows ever more slowly
const TAU = Math.PI * 2;
const linear = (v) => v ** 2.2;

const rays = Array.from({ length: RAYS }, (_, k) => { // over a half ball, more of them where they count more
  const [u, a] = [(k + 0.5) / RAYS, k * 2.399963];
  const r = Math.sqrt(u);
  return [Math.cos(a) * r, Math.sin(a) * r, Math.sqrt(1 - u)];
});

let way = null;
let group = null;
let told = []; // all of which it was made, one after the other: for another screen it is made of the same again
const queue = [];
let working = false;
onmessage = ({ data }) => {
  if (data.drop != null) {
    for (const job of queue) if (job.scene === data.drop) job.dropped = true;
    return;
  }
  if (data.lay || data.screen) {
    if (data.anew) told = [];
    if (data.group !== undefined) group = data.group && Score.of(data.group);
    if (data.lay) told.push({ lay: data.lay, keep: data.keep });
    else way = null;
    for (const { lay, keep } of data.lay ? [data] : told) way = new Way(planned({ ...lay, screen: data.screen ?? lay.screen }), data.anew ? null : way, keep);
    postMessage({ way: way.plain(), anew: data.anew, turned: !data.lay });
    return;
  }
  const job = furnished(data);
  if (!job) return; // there is another way by now
  queue.push(job);
  if (!working) work();
};

/** The things of a scene, where they stand, and its lamps. */
function furnished({ scene, light, stones }) {
  const s = way.scenes.find((q) => q.id === scene);
  if (!s) return null;
  const { own } = s;
  const { matters } = own;
  const ground = { relief: 0, wet: 0, ...own.ground };
  const land = way.relief(s, ground.relief);
  const stage = group && settled(group, way, s, (x, z) => surface(land, x, z));
  const clear = stage?.fits ? clearing(group, way, s, stage) : null;
  const behind = backdrop(s, ground, clear);
  const hosts = s.boards.flatMap((b) => way.host(b).map((it) => ({ ...it, parts: it.parts.map((p) => ({ ...p, matter: own.board })) })));
  const items = thinned([...(clear ? hosts.filter(clear) : hosts), ...way.things(s, { ...own, ground }, clear)], matters, corners(behind, matters));
  const jumps = steps(way, s, items);
  items.push(...behind);
  for (const it of items) it.model = !!it.name && it.name !== 'host' && !it.crossing && !s.own.forms[it.name]?.hole && it.name !== s.thing && it.name !== s.from?.thing;
  const [lamps, beams] = [[], []];
  for (const it of items) for (const p of it.parts) {
    const m = matters[p.matter];
    if (p.kind === 'beam' && m && beams.length < BEAMS) {
      const at = placed(p, it);
      const [long, wide] = [p.h * it.size, (p.w * it.size) / 2];
      const down = [1, 4, 7].map((c) => -at[c] / it.size);
      beams.push({ from: [9, 10, 11].map((c, k) => at[c] - down[k] * long), down, long, wide, color: [m.r, m.g, m.b].map(linear), glow: m.glow });
    }
    if (!(m?.glow > 0.2) || !/ball|post|block|ring|disc|dome|crystal|cone|tube/.test(p.kind)) continue;
    const [c, z, k] = [Math.cos(it.yaw), Math.sin(it.yaw), it.size];
    const large = Math.max(p.w, Math.min(p.h, 3), 0.2) * k;
    lamps.push({ x: it.x + (c * p.x + z * p.z) * k, y: it.y + (p.y + p.h / 2) * k, z: it.z + (c * p.z - z * p.x) * k, r: large * (p.kind === 'ring' ? 1.1 : 1.9) + 0.25, color: [m.r, m.g, m.b].map(linear), glow: Math.min(0.9, m.glow * (p.kind === 'ring' || large > 3 ? 0.12 : 0.34)) });
  }
  const crowd = lamps.map((a) => lamps.reduce((n, b) => n + Math.max(0, 1 - Math.hypot(a.x - b.x, a.y - b.y, a.z - b.z) / b.r), 0));
  for (const [k, n] of crowd.entries()) lamps[k].glow /= Math.max(1, n); // the sparks of a firework shine as one light, not each upon the other
  for (const { from, down, long, wide, color, glow } of beams) for (let k = 0; k < PEARLS; k++) { // light in the air, a chain of soft spots that grow as they come down
    const u = 0.06 + (0.9 * k) / (PEARLS - 1);
    const [x, y, z] = from.map((v, c) => v + down[c] * long * u);
    lamps.push({ x, y, z, r: Math.max((long / PEARLS) * 0.95, wide * (0.25 + u) * 1.25), color, glow: -Math.min(0.3, glow * 0.085 * (1.15 - u)) });
  }
  postMessage({ scene, lamps, jumps, stage: stage && { x: stage.x, y: stage.y, z: stage.z, a: stage.a, fits: stage.fits } });
  const g = matters[ground.matter];
  return { scene, stones, items, matters, beams, light: { ...light, floor: [g.r, g.g, g.b].map(linear) }, ground: { ...land, matter: ground.matter, sea: ground.sea } };
}

async function work() {
  working = true;
  while (queue.length) {
    for (const job of queue) if (!job.made && !job.dropped) await shape(job); // all of a scene can be seen before the next one gets its light
    const job = queue[0];
    if (!job.dropped) await enlighten(job);
    queue.shift();
  }
  working = false;
}

/** What is behind everything, all round the way: the walls of a hall, or the city, the mountains and the wood; between them, wherever one looks, the great thing of
 *  the scene as a giant. It stands behind all lines and never where a link needs the room. A scene that lies on a thing has that thing's scene around it. */
function backdrop(s, ground, clear) {
  const { back, middle: [mx, mz] } = s;
  if (!back || s.small) return [];
  const out = [];
  const off = Math.max(back.off, ...[...s.boards, ...(s.hero ? [{ x: s.heart[0], z: s.heart[1], w: s.heartRoom * 2 }] : [])].map((b) => way.away(s, b.x, b.z) + b.w / 2 + 2));
  const rim = Array.from({ length: 121 }, (_, k) => { // so far from the way in every direction
    const a = (k / 120) * TAU;
    let r = off;
    while (way.away(s, mx + Math.cos(a) * r, mz + Math.sin(a) * r) < off) r += 1;
    return [mx + Math.cos(a) * r, mz + Math.sin(a) * r];
  });
  const put = (name, size, k, more) => {
    const form = s.own.forms[name];
    if (!form) return;
    const [p, q] = [rim[(k + 118) % 120], rim[(k + 2) % 120]];
    for (const further of [0, 0.15, 0.35, 0.6]) { // what is wide would reach before a line: it stands further away, or not at all
      const [x, z] = rim[k % 120].map((v, c) => v + (v - s.middle[c]) * (more + further));
      if (way.stopped(s, x, z, back.close ? 0.5 : 3)) return;
      const item = { name, back: true, parts: form.parts, x, y: way.ground(s, x, z, ground.relief) - (ground.relief ? 0.6 : 0), z, yaw: back.close ? Math.atan2(p[1] - q[1], q[0] - p[0]) : Math.PI / 2 - Math.atan2(mz - z, mx - x), size, seed: way.seed + k * 13 };
      if (way.hides(s, item, s.own.matters) || (clear && !clear(item))) continue;
      out.push(item);
      return;
    }
  };
  let [free, n] = [0, 0];
  for (let k = 0; k < 120; k++) { // one beside the other
    if (k) free -= Math.hypot(rim[k][0] - rim[k - 1][0], rim[k][1] - rim[k - 1][1]);
    if (free > 0) continue;
    const { form, size } = back.forms[(n + (back.close ? 0 : Math.floor(chance(way.seed, n, s.k) * 2))) % back.forms.length];
    const wide = 2 * (s.own.forms[form]?.r ?? 8) * size;
    const large = back.close ? size : size * (0.85 + 0.4 * chance(way.seed, n, s.k + 9));
    put(form, large, k, back.close ? 0 : 0.12 * chance(way.seed, n, s.k + 5));
    free += back.close ? wide : wide * 1.05 + 5 * chance(way.seed, n, s.k + 7);
    n++;
  }
  if (back.giant) for (let k = 0; k < 6; k++) put(back.giant.form, back.giant.size, Math.round(k * 20 + 14 * chance(way.seed, k, s.k + 3)), back.close ? -0.12 : -0.08);
  return out;
}

/** Of how many corners things are. */
function corners(items, matters) {
  const each = new Map();
  return items.reduce((all, it) => {
    if (!each.has(it.name)) {
      const one = new Mesh();
      build(one, it, matters);
      each.set(it.name, one.n);
    }
    return all + each.get(it.name);
  }, 0);
}

/** So many copies of a form as a phone can draw: they stay spread as they were, only wider apart. `spent`: corners that what is behind them takes already. */
function thinned(items, matters, spent) {
  const kinds = new Map();
  for (const it of items) {
    if (it.name === 'host' || it.crossing) continue;
    if (!kinds.has(it.name)) {
      const one = new Mesh();
      build(one, it, matters);
      kinds.set(it.name, { each: one.n + 80 * boxes(it, matters).length, all: 0, seen: 0 });
    }
    kinds.get(it.name).all++;
  }
  const many = [...kinds.values()].filter((k) => k.all > 2);
  const sum = (of) => of.reduce((a, k) => a + k.each * k.all, 0);
  const share = Math.max(0.05, (CORNERS - spent - (sum([...kinds.values()]) - sum(many))) / sum(many));
  if (!(share < 1)) return items;
  return items.filter((it) => {
    const k = kinds.get(it.name);
    if (!k || k.all <= 2 || it.crossing) return true;
    const keep = Math.max(2, Math.round(k.all * share)) / k.all;
    const i = k.seen++;
    return Math.floor((i + 1) * keep + 1e-6) > Math.floor(i * keep + 1e-6);
  });
}

/** The triangles of a scene. */
async function shape(job) {
  const { items, matters, ground } = job;
  const still = items.filter((it) => !it.moves && !it.back && !it.model);
  job.lists = [];
  for (let k = 0; k < still.length; k += PIECE) job.lists.push(still.slice(k, k + PIECE));
  job.lists.push(...items.filter((it) => it.moves && !it.model).map((it) => [it])); // what moves is a piece of its own
  job.lists.push(...items.filter((it) => it.model).map((it) => [it])); // a model takes its shape's place, so it is a piece of its own
  const behind = items.filter((it) => it.back && !it.model);
  for (let k = 0; k < behind.length; k += 5) job.lists.push(behind.slice(k, k + 5)); // it stands in the order in which one looks round
  job.made = [floor(job)];
  for (const list of job.lists) {
    const mesh = new Mesh();
    for (const it of list) build(mesh, it, matters);
    job.made.push(mesh);
    if (job.made.length % 4 === 0) await breath();
  }
  job.runs = job.made.map((mesh) => mesh.part());
  for (const id of job.made.keys()) send(job, id, false);
  const { heights, x0, z0, step, nx, nz } = ground;
  const grid = heights.some((v) => v !== 0) ? { heights, x0, z0, step, nx, nz } : null;
  postMessage({ scene: job.scene, shaped: true, ground: grid, ...(job.stones && { stones: hiding(job) }) }, grid ? [heights.buffer] : []);
}

/** What of a scene can stand before somebody, as boxes for meets(), with high grass: of exactly the things that have become triangles. `id`: the piece that each belongs to. */
const hiding = ({ lists, matters }) => lists.flatMap((list, k) => list.flatMap((it) => boxes(it, matters, true).map(({ x, y, z, ax, ay, az, hx, hy, hz }) => ({ id: k + 1, x, y, z, ax, ay, az, hx, hy, hz }))));

/** And how much light comes to every corner of it. */
async function enlighten(job) {
  const stones = job.items.flatMap((it) => boxes(it, job.matters)).filter((b) => b.m.glow > 0.2 || b.hx + b.hy + b.hz - Math.max(b.hx, b.hy, b.hz) > 0.09); // what is thin as a stick shades nothing
  const grid = lay(stones);
  const lamps = stones.filter((b) => b.m.glow > 0.2);
  let since = performance.now();
  for (const [id, mesh] of job.made.entries()) {
    const back = !!job.lists[id - 1]?.[0].back;
    const known = new Map(); // triangles share their corners: the light of each is worked out once
    for (let v = 0; v < mesh.n; v++) {
      const [f, o] = [(v * STRIDE) >> 2, v * STRIDE];
      const key = `${Math.round(mesh.f[f] * 100)} ${Math.round(mesh.f[f + 1] * 100)} ${Math.round(mesh.f[f + 2] * 100)} ${mesh.b[o + 12] >> 2} ${mesh.b[o + 13] >> 2} ${mesh.b[o + 14] >> 2}`;
      const twin = known.get(key);
      if (twin === undefined) {
        known.set(key, v);
        shine(mesh, v, grid, lamps, job.beams, job.light, back);
      } else mesh.s.copyWithin((o + 32) >> 1, (twin * STRIDE + 32) >> 1, (twin * STRIDE + 40) >> 1);
      if (v % 256 === 255 && performance.now() - since > 40) {
        await breath();
        since = performance.now();
        if (job.dropped) return;
        for (const other of queue) if (!other.made && !other.dropped) await shape(other);
      }
    }
  }
  for (const id of job.made.keys()) send(job, id, true);
  postMessage({ scene: job.scene, done: true });
}

function send(job, id, lit) {
  const mesh = job.made[id];
  if (!mesh.n) return;
  const box = (mesh.box ??= extent(mesh)); // light moves no corner
  const bytes = lit && mesh.bytes.buffer.transferToFixedLength ? new Uint8Array(mesh.bytes.buffer.transferToFixedLength(mesh.n * STRIDE)) : mesh.bytes.slice(0, mesh.n * STRIDE); // with its light a mesh is done with
  const one = id ? job.lists[id - 1][0] : null;
  const moves = one?.moves ? { ...one.moves, x: one.x, y: one.moves.kind === 'swinging' ? box[4] : one.y, z: one.z, yaw: one.yaw, high: box[4] - box[1], half: ((box[3] - box[0]) * Math.abs(Math.cos(one.yaw)) + (box[5] - box[2]) * Math.abs(Math.sin(one.yaw))) / 2, seed: one.seed % 7 } : null;
  const alone = !!one && job.lists[id - 1].length === 1;
  const form = alone && one.model ? way.scenes.find((q) => q.id === job.scene)?.own.forms[one.name] : null;
  const model = form ? { id, name: one.name, x: one.x, y: one.y, z: one.z, yaw: one.yaw, size: one.size, seed: one.seed, when: one.when, moves, back: !!one.back, high: form.high, r: form.r, light: job.light } : null;
  postMessage({ scene: job.scene, id, n: mesh.n, runs: job.runs[id], bytes, lit, box, back: !!one?.back, moves, hold: !!model, ...(model && { model }) }, [bytes.buffer]);
}
const breath = () => new Promise((ok) => setTimeout(ok));

/** The ground, finer near the way. Where there is a sea it begins some way off, on the side on which the great thing does not stand. */
function floor({ ground, matters, scene }) {
  const out = new Mesh(1 << 15);
  const m = matters[ground.matter];
  out.of(m, 3);
  out.at = [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
  const { heights, x0, z0, step, nx, nz, near } = ground;
  const h = (i, j) => heights[Math.min(nz - 1, Math.max(0, j)) * nx + Math.min(nx - 1, Math.max(0, i))];
  const corner = (i, j) => out.corner(x0 + i * step, h(i, j), z0 + j * step, (h(i - 1, j) - h(i + 1, j)) / (2 * step), 1, (h(i, j - 1) - h(i, j + 1)) / (2 * step), x0 + i * step, z0 + j * step);
  const s = way.scenes.find((q) => q.id === scene);
  const sea = ground.sea && !s?.small && matters[ground.sea];
  const wet = (x, z) => {
    let [least, k] = [Infinity, 0];
    for (let q = 0; q < s.points.length - 1; q += 6) {
      const d = (s.points[q][0] - x) ** 2 + (s.points[q][1] - z) ** 2;
      if (d < least) [least, k] = [d, q];
    }
    const [p, q] = [s.points[k], s.points[k + 1]];
    return ((q[0] - p[0]) * (z - p[1]) - (q[1] - p[1]) * (x - p[0])) * s.side < 0 && Math.sqrt(least) > 7 + 1.5 * Math.sin(x * 0.21) + 1.2 * Math.sin(z * 0.17);
  };
  for (let j = 0; j + 1 < nz; j++) for (let i = 0; i + 1 < nx; i++) if (near[j * nx + i] && near[j * nx + i + 1] && near[(j + 1) * nx + i] && near[(j + 1) * nx + i + 1]) {
    if (sea) out.of(wet(x0 + i * step, z0 + j * step) ? sea : m, 3);
    for (const [a, b] of [[0, 0], [0, 1], [1, 1], [0, 0], [1, 1], [1, 0]]) corner(i + a, j + b);
  }
  return out;
}

function extent(mesh) {
  const b = [Infinity, Infinity, Infinity, -Infinity, -Infinity, -Infinity];
  for (let v = 0; v < mesh.n; v++) for (let c = 0; c < 3; c++) {
    const x = mesh.f[v * (STRIDE >> 2) + c];
    if (x < b[c]) b[c] = x;
    if (x > b[c + 3]) b[c + 3] = x;
  }
  return b;
}

/** What light a direction of the sky sends, into `out`. */
function sky(light, y, out) {
  if (y < -0.02) for (let c = 0; c < 3; c++) out[c] = light.low[c] * 0.25;
  else {
    const u = Math.min(1, Math.max(0, y)) ** 0.55;
    for (let c = 0; c < 3; c++) out[c] = light.low[c] * (1 - u) + light.top[c] * u;
  }
  return out;
}

function put(mesh, v, r, g, b) {
  const o = (v * STRIDE + 32) >> 1;
  mesh.s[o] = Math.min(65535, Math.sqrt(r / 8) * 65535);
  mesh.s[o + 1] = Math.min(65535, Math.sqrt(g / 8) * 65535);
  mesh.s[o + 2] = Math.min(65535, Math.sqrt(b / 8) * 65535);
  mesh.s[o + 3] = 65535;
}

/** Boxes by the squares of the ground they stand on. */
function lay(all) {
  const cells = new Map();
  for (const b of all) {
    const [ex, ez] = [0, 2].map((c) => Math.abs(b.ax[c]) * b.hx + Math.abs(b.ay[c]) * b.hy + Math.abs(b.az[c]) * b.hz);
    b.ey = Math.abs(b.ax[1]) * b.hx + Math.abs(b.ay[1]) * b.hy + Math.abs(b.az[1]) * b.hz;
    b.lit = [linear(b.m.r), linear(b.m.g), linear(b.m.b)];
    b.wide = 4 * Math.max(b.hx * b.hy, b.hx * b.hz, b.hy * b.hz); // the larger face of it
    for (let i = Math.floor((b.x - ex) / CELL); i <= Math.floor((b.x + ex) / CELL); i++) for (let j = Math.floor((b.z - ez) / CELL); j <= Math.floor((b.z + ez) / CELL); j++) {
      const key = i * 4096 + j;
      if (!cells.has(key)) cells.set(key, []);
      cells.get(key).push(b);
    }
  }
  return cells;
}

let mark = 0;
/** The first box in a direction, or null; `skip` is where one stands oneself. */
function look(grid, x, y, z, dx, dy, dz, most, except = null) {
  mark++;
  let i = Math.floor(x / CELL);
  let j = Math.floor(z / CELL);
  const si = dx < 0 ? -1 : 1;
  const sj = dz < 0 ? -1 : 1;
  const ti = CELL / Math.max(1e-6, Math.abs(dx));
  const tj = CELL / Math.max(1e-6, Math.abs(dz));
  let ni = (si > 0 ? (i + 1) * CELL - x : x - i * CELL) / Math.max(1e-6, Math.abs(dx));
  let nj = (sj > 0 ? (j + 1) * CELL - z : z - j * CELL) / Math.max(1e-6, Math.abs(dz));
  let best = null;
  let at = most;
  let t = 0;
  while (t < at) {
    const cell = grid.get(i * 4096 + j);
    if (cell) for (let k = 0; k < cell.length; k++) {
      const b = cell[k];
      if (b.mark === mark || b === except) continue;
      b.mark = mark;
      const d = meets(b, x, y, z, dx, dy, dz);
      if (d > 0.03 && d < at) {
        best = b;
        at = d;
      }
    }
    if (ni < nj) { t = ni; ni += ti; i += si; } else { t = nj; nj += tj; j += sj; }
  }
  look.at = at;
  return best;
}

const sum = new Float64Array(3);
const above = new Float64Array(3); // what the sky sends, for the moment
/** The light of one corner. What is behind everything is looked at from afar: a third of the looks is enough for it, and no lamp's shadow. */
function shine(mesh, v, grid, lamps, beams, light, back) {
  const f = v * (STRIDE >> 2);
  const o = v * STRIDE;
  const n0 = mesh.b[o + 12] / 127;
  const n1 = mesh.b[o + 13] / 127;
  const n2 = mesh.b[o + 14] / 127;
  const x = mesh.f[f] + n0 * 0.06;
  const y = Math.max(0.02, mesh.f[f + 1] + n1 * 0.06);
  const z = mesh.f[f + 2] + n2 * 0.06;
  // two directions across the normal
  const flat = Math.abs(n1) > 0.9;
  let u0 = flat ? 0 : -n2;
  let u1 = flat ? n2 : 0;
  let u2 = flat ? -n1 : n0;
  const l = Math.hypot(u0, u1, u2) || 1;
  u0 /= l; u1 /= l; u2 /= l;
  const w0 = n1 * u2 - n2 * u1;
  const w1 = n2 * u0 - n0 * u2;
  const w2 = n0 * u1 - n1 * u0;
  const { sun, sunny, fill } = light;
  sum.fill(0);
  let looks = 0;
  for (let k = back ? 1 : 0; k < RAYS; k += back ? 3 : 1) {
    const [a, b, c] = rays[k];
    looks++;
    const dx = u0 * a + w0 * b + n0 * c;
    const dy = u1 * a + w1 * b + n1 * c;
    const dz = u2 * a + w2 * b + n2 * c;
    const down = dy < -0.02 ? -y / dy : Infinity; // the ground gives light back, too
    const hit = look(grid, x, y, z, dx, dy, dz, Math.min(FAR, down));
    if (hit) {
      if (hit.m.glow > 0.2) continue; // its light is reckoned below
      const face = Math.max(0, -(dx * sun[0] + dy * sun[1] + dz * sun[2])) * 0.35 + 0.1;
      sky(light, 0.4, above);
      for (let q = 0; q < 3; q++) sum[q] += hit.lit[q] * (sunny[q] * face + above[q] * 0.35 + fill[q]) * hit.thin + (1 - hit.thin) * above[q];
    } else if (down < FAR) {
      sky(light, 0.6, above);
      for (let q = 0; q < 3; q++) sum[q] += light.floor[q] * (sunny[q] * Math.max(0, sun[1]) * 0.6 + above[q] * 0.6 + fill[q]);
    } else {
      sky(light, dy, above);
      for (let q = 0; q < 3; q++) sum[q] += above[q];
    }
  }
  for (let q = 0; q < 3; q++) sum[q] = sum[q] / looks + fill[q];
  let first = null; // only the strongest throw shadows: scenes hung with a hundred small lamps are no slower than others
  let second = null;
  let third = null;
  for (let k = 0; k < lamps.length; k++) {
    const b = lamps[k];
    const dx = b.x - x;
    const dy = b.y - y;
    const dz = b.z - z;
    const d2 = dx * dx + dy * dy + dz * dz;
    if (d2 > 700) continue;
    const d = Math.sqrt(d2) || 1;
    const cos = (dx * n0 + dy * n1 + dz * n2) / d;
    const near = Math.min(1, b.wide / d2);
    const e = (b.m.glow * b.wide * Math.max(0, cos * (1 - near * 0.4) + near * 0.4) * 0.9) / (d2 + b.wide * 0.4 + 0.3);
    if (e < 0.004) continue;
    b.sends = e;
    for (let q = 0; q < 3; q++) sum[q] += b.lit[q] * e;
    if (!first || e > first.sends) { third = second; second = first; first = b; }
    else if (!second || e > second.sends) { third = second; second = b; }
    else if (!third || e > third.sends) third = b;
  }
  if (!back) for (let k = 0; k < 3; k++) {
    const b = k === 0 ? first : k === 1 ? second : third;
    if (!b) break;
    const dx = b.x - x;
    const dy = b.y - y;
    const dz = b.z - z;
    const d = Math.hypot(dx, dy, dz) || 1;
    const hit = look(grid, x, y, z, dx / d, dy / d, dz / d, d * 0.97, b);
    if (hit && hit.m !== b.m) for (let q = 0; q < 3; q++) sum[q] -= b.lit[q] * b.sends * hit.thin;
  }
  for (const { from, down, long, wide, color, glow } of beams) {
    const d = [x - from[0], y - from[1], z - from[2]];
    const t = d[0] * down[0] + d[1] * down[1] + d[2] * down[2];
    if (t < 0.3 || t > long * 1.2) continue;
    const r = Math.hypot(d[0] - down[0] * t, d[1] - down[1] * t, d[2] - down[2] * t) / (wide * (0.12 + (0.88 * t) / long));
    if (r > 1.25) continue;
    const e = glow * 0.8 * Math.min(1, (1.25 - r) / 0.6) * Math.max(0.12, -(n0 * down[0] + n1 * down[1] + n2 * down[2]));
    for (let c = 0; c < 3; c++) sum[c] += color[c] * e;
  }
  const most = Math.max(sum[0], sum[1], sum[2]); // many lamps together do not burn a wall to white
  const soft = most > MUCH ? (MUCH + (most - MUCH) / (1 + (most - MUCH) / 0.7)) / most : 1;
  put(mesh, v, sum[0] * soft, sum[1] * soft, sum[2] * soft);
}
