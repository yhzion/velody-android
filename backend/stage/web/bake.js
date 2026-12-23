// The surveyor, the mason and the lamplighter of a song's space, beside the page: lays the way (way.js), puts the things of a scene where they belong,
// makes triangles of their forms (forms.js), and then works out for every corner how much light comes to it from the sky, from the lamps and from
// what stands around it.
// In: {lay: what a Way is made of, keep, anew}, {scene, light}, or {drop: scene}. Out: {way}; {scene, lamps}; {scene, id, bytes, n, box, moves, lit} for every piece,
// first without and then with its light.
import { boxes, build, chance, meets, Mesh, placed, STRIDE } from './forms.js';
import { planned, Way } from './way.js';

const PIECE = 9; // things in a piece
const CORNERS = 90000; // of the triangles of a scene, about, and 80 for every box that may stand in the light; what stands there many times gives way
const [BEAMS, PEARLS] = [8, 8]; // beams of light in a scene, and of how many spots one is made
const RAYS = 26;
const FAR = 26; // m a look for light goes
const CELL = 4; // m
const TAU = Math.PI * 2;
const linear = (v) => v ** 2.2;

const rays = Array.from({ length: RAYS }, (_, k) => { // over a half ball, more of them where they count more
  const [u, a] = [(k + 0.5) / RAYS, k * 2.399963];
  const r = Math.sqrt(u);
  return [Math.cos(a) * r, Math.sin(a) * r, Math.sqrt(1 - u)];
});

let way = null;
const queue = [];
let working = false;
onmessage = ({ data }) => {
  if (data.drop != null) {
    for (const job of queue) if (job.scene === data.drop) job.dropped = true;
    return;
  }
  if (data.lay) {
    way = new Way(planned(data.lay), data.anew ? null : way, data.keep);
    postMessage({ way: way.plain(), anew: data.anew });
    return;
  }
  const job = furnished(data);
  if (!job) return; // there is another way by now
  queue.push(job);
  if (!working) work();
};

/** The things of a scene, where they stand, and its lamps. */
function furnished({ scene, light }) {
  const s = way.scenes.find((q) => q.id === scene);
  if (!s) return null;
  const { own } = s;
  const { matters } = own;
  const ground = { relief: 0, wet: 0, ...own.ground };
  const items = thinned([...s.boards.flatMap((b) => way.host(b).map((it) => ({ ...it, parts: it.parts.map((p) => ({ ...p, matter: own.board })) }))), ...way.things(s, { ...own, ground })], matters);
  items.push(...backdrop(s, ground));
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
  for (const { from, down, long, wide, color, glow } of beams) for (let k = 0; k < PEARLS; k++) { // light in the air, a chain of soft spots that grow as they come down
    const u = 0.06 + (0.9 * k) / (PEARLS - 1);
    const [x, y, z] = from.map((v, c) => v + down[c] * long * u);
    lamps.push({ x, y, z, r: Math.max((long / PEARLS) * 0.95, wide * (0.25 + u) * 1.25), color, glow: -Math.min(0.3, glow * 0.085 * (1.15 - u)) });
  }
  postMessage({ scene, lamps });
  const g = matters[ground.matter];
  return { scene, items, matters, beams, light: { ...light, floor: [g.r, g.g, g.b].map(linear) }, ground: { ...way.relief(s, ground.relief), matter: ground.matter } };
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
function backdrop(s, ground) {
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
    const [x, z] = rim[k % 120].map((v, c) => v + (v - s.middle[c]) * more);
    if (!form || way.stopped(s, x, z, back.close ? 0.5 : 3)) return;
    const [p, q] = [rim[(k + 118) % 120], rim[(k + 2) % 120]];
    out.push({ name, back: true, parts: form.parts, x, y: way.ground(s, x, z, ground.relief) - (ground.relief ? 0.6 : 0), z, yaw: back.close ? Math.atan2(p[1] - q[1], q[0] - p[0]) : Math.PI / 2 - Math.atan2(mz - z, mx - x), size, seed: way.seed + k * 13 });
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

/** So many copies of a form as a phone can draw: they stay spread as they were, only wider apart. */
function thinned(items, matters) {
  const kinds = new Map();
  for (const it of items) {
    if (it.name === 'host') continue;
    if (!kinds.has(it.name)) {
      const one = new Mesh();
      build(one, it, matters);
      kinds.set(it.name, { each: one.n + 80 * boxes(it, matters).length, all: 0, seen: 0 });
    }
    kinds.get(it.name).all++;
  }
  const many = [...kinds.values()].filter((k) => k.all > 2);
  const sum = (of) => of.reduce((a, k) => a + k.each * k.all, 0);
  const share = Math.max(0.05, (CORNERS - (sum([...kinds.values()]) - sum(many))) / sum(many));
  if (!(share < 1)) return items;
  return items.filter((it) => {
    const k = kinds.get(it.name);
    if (!k || k.all <= 2) return true;
    const keep = Math.max(2, Math.round(k.all * share)) / k.all;
    const i = k.seen++;
    return Math.floor((i + 1) * keep + 1e-6) > Math.floor(i * keep + 1e-6);
  });
}

/** The triangles of a scene. */
async function shape(job) {
  const { items, matters, ground } = job;
  const still = items.filter((it) => !it.moves && !it.back);
  job.lists = [];
  for (let k = 0; k < still.length; k += PIECE) job.lists.push(still.slice(k, k + PIECE));
  job.lists.push(...items.filter((it) => it.moves).map((it) => [it])); // what moves is a piece of its own
  const behind = items.filter((it) => it.back);
  for (let k = 0; k < behind.length; k += 5) job.lists.push(behind.slice(k, k + 5)); // it stands in the order in which one looks round
  job.made = [floor(job)];
  for (const list of job.lists) {
    const mesh = new Mesh();
    for (const it of list) build(mesh, it, matters);
    job.made.push(mesh);
    if (job.made.length % 4 === 0) await breath();
  }
  for (const id of job.made.keys()) send(job, id, false);
  postMessage({ scene: job.scene, shaped: true });
}

/** And how much light comes to every corner of it. */
async function enlighten(job) {
  const stones = job.items.flatMap((it) => boxes(it, job.matters));
  const grid = lay(stones);
  const lamps = stones.filter((b) => b.m.glow > 0.2);
  let since = performance.now();
  for (const [id, mesh] of job.made.entries()) {
    const known = new Map(); // triangles share their corners: the light of each is worked out once
    for (let v = 0; v < mesh.n; v++) {
      const [f, o] = [(v * STRIDE) >> 2, v * STRIDE];
      const key = `${Math.round(mesh.f[f] * 200)} ${Math.round(mesh.f[f + 1] * 200)} ${Math.round(mesh.f[f + 2] * 200)} ${mesh.b[o + 12]} ${mesh.b[o + 13]} ${mesh.b[o + 14]}`;
      const twin = known.get(key);
      if (twin === undefined) {
        known.set(key, v);
        shine(mesh, v, grid, lamps, job.beams, job.light);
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
  const bytes = mesh.bytes.slice(0, mesh.n * STRIDE);
  const one = id ? job.lists[id - 1][0] : null;
  const box = extent(mesh);
  postMessage({ scene: job.scene, id, n: mesh.n, bytes, lit, box, back: !!one?.back, moves: one?.moves ? { ...one.moves, x: one.x, y: one.moves.kind === 'swinging' ? box[4] : one.y, z: one.z, yaw: one.yaw, high: box[4] - box[1], half: ((box[3] - box[0]) * Math.abs(Math.cos(one.yaw)) + (box[5] - box[2]) * Math.abs(Math.sin(one.yaw))) / 2, seed: one.seed % 7 } : null }, [bytes.buffer]);
}
const breath = () => new Promise((ok) => setTimeout(ok));

/** The ground, finer near the way. */
function floor({ ground, matters }) {
  const out = new Mesh(1 << 15);
  const m = matters[ground.matter];
  out.of(m, 3);
  out.at = [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
  const { heights, x0, z0, step, nx, nz, near } = ground;
  const h = (i, j) => heights[Math.min(nz - 1, Math.max(0, j)) * nx + Math.min(nx - 1, Math.max(0, i))];
  const corner = (i, j) => out.corner(x0 + i * step, h(i, j), z0 + j * step, (h(i - 1, j) - h(i + 1, j)) / (2 * step), 1, (h(i, j - 1) - h(i, j + 1)) / (2 * step), x0 + i * step, z0 + j * step);
  for (let j = 0; j + 1 < nz; j++) for (let i = 0; i + 1 < nx; i++) if (near[j * nx + i] && near[j * nx + i + 1] && near[(j + 1) * nx + i] && near[(j + 1) * nx + i + 1]) for (const [a, b] of [[0, 0], [0, 1], [1, 1], [0, 0], [1, 1], [1, 0]]) corner(i + a, j + b);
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

/** What light a direction of the sky sends. */
function sky(light, y) {
  const u = Math.min(1, Math.max(0, y)) ** 0.55;
  return y < -0.02 ? light.low.map((v) => v * 0.25) : [0, 1, 2].map((c) => light.low[c] * (1 - u) + light.top[c] * u);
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
  let [i, j] = [Math.floor(x / CELL), Math.floor(z / CELL)];
  const [si, sj] = [Math.sign(dx) || 1, Math.sign(dz) || 1];
  const [ti, tj] = [CELL / Math.max(1e-6, Math.abs(dx)), CELL / Math.max(1e-6, Math.abs(dz))];
  let ni = ((si > 0 ? (i + 1) * CELL - x : x - i * CELL)) / Math.max(1e-6, Math.abs(dx));
  let nj = ((sj > 0 ? (j + 1) * CELL - z : z - j * CELL)) / Math.max(1e-6, Math.abs(dz));
  let [best, at, t] = [null, most, 0];
  while (t < at) {
    for (const b of grid.get(i * 4096 + j) ?? []) {
      if (b.mark === mark || b === except) continue;
      b.mark = mark;
      const d = meets(b, x, y, z, dx, dy, dz);
      if (d > 0.03 && d < at) [best, at] = [b, d];
    }
    if (ni < nj) { t = ni; ni += ti; i += si; } else { t = nj; nj += tj; j += sj; }
  }
  look.at = at;
  return best;
}

function shine(mesh, v, grid, lamps, beams, light) {
  const f = v * (STRIDE >> 2);
  const o = v * STRIDE;
  const n = [mesh.b[o + 12] / 127, mesh.b[o + 13] / 127, mesh.b[o + 14] / 127];
  const [x, y, z] = [mesh.f[f] + n[0] * 0.06, Math.max(0.02, mesh.f[f + 1] + n[1] * 0.06), mesh.f[f + 2] + n[2] * 0.06];
  const up = Math.abs(n[1]) > 0.9 ? [1, 0, 0] : [0, 1, 0];
  let u = [n[1] * up[2] - n[2] * up[1], n[2] * up[0] - n[0] * up[2], n[0] * up[1] - n[1] * up[0]];
  const l = Math.hypot(...u);
  u = u.map((q) => q / l);
  const w = [n[1] * u[2] - n[2] * u[1], n[2] * u[0] - n[0] * u[2], n[0] * u[1] - n[1] * u[0]];
  const sum = [0, 0, 0];
  for (const [a, b, c] of rays) {
    const [dx, dy, dz] = [0, 1, 2].map((q) => u[q] * a + w[q] * b + n[q] * c);
    let most = FAR;
    const down = dy < -0.02 ? -y / dy : Infinity; // the ground gives light back, too
    if (down < most) most = down;
    const hit = look(grid, x, y, z, dx, dy, dz, most);
    if (hit) {
      if (hit.m.glow > 0.2) continue; // its light is reckoned below
      const face = Math.max(0, -(dx * light.sun[0] + dy * light.sun[1] + dz * light.sun[2])) * 0.35 + 0.1;
      const s = sky(light, 0.4);
      for (let c = 0; c < 3; c++) sum[c] += hit.lit[c] * (light.sunny[c] * face + s[c] * 0.35 + light.fill[c]) * (hit.thin) + (1 - hit.thin) * s[c];
    } else if (down < FAR) {
      const s = sky(light, 0.6);
      for (let c = 0; c < 3; c++) sum[c] += light.floor[c] * (light.sunny[c] * Math.max(0, light.sun[1]) * 0.6 + s[c] * 0.6 + light.fill[c]);
    } else {
      const s = sky(light, dy);
      for (let c = 0; c < 3; c++) sum[c] += s[c];
    }
  }
  for (let c = 0; c < 3; c++) sum[c] = sum[c] / RAYS + light.fill[c];
  let [first, second, third] = [null, null, null]; // only the strongest throw shadows: scenes hung with a hundred small lamps are no slower than others
  for (const b of lamps) {
    const [dx, dy, dz] = [b.x - x, b.y - y, b.z - z];
    const d2 = dx * dx + dy * dy + dz * dz;
    if (d2 > 700) continue;
    const d = Math.sqrt(d2) || 1;
    const cos = (dx * n[0] + dy * n[1] + dz * n[2]) / d;
    const size = 4 * Math.max(b.hx * b.hy, b.hx * b.hz, b.hy * b.hz); // the larger face of it
    const near = Math.min(1, size / d2);
    const wrap = Math.max(0, cos * (1 - near * 0.4) + near * 0.4);
    const e = (b.m.glow * size * wrap * 0.9) / (d2 + size * 0.4 + 0.3);
    if (e < 0.004) continue;
    b.sends = e;
    for (let c = 0; c < 3; c++) sum[c] += b.lit[c] * e;
    if (!first || e > first.sends) [first, second, third] = [b, first, second];
    else if (!second || e > second.sends) [second, third] = [b, second];
    else if (!third || e > third.sends) third = b;
  }
  for (const b of [first, second, third]) if (b) {
    const [dx, dy, dz] = [b.x - x, b.y - y, b.z - z];
    const d = Math.hypot(dx, dy, dz) || 1;
    const hit = look(grid, x, y, z, dx / d, dy / d, dz / d, d * 0.97, b);
    if (hit && hit.m !== b.m) for (let c = 0; c < 3; c++) sum[c] -= b.lit[c] * b.sends * hit.thin;
  }
  for (const { from, down, long, wide, color, glow } of beams) {
    const d = [x - from[0], y - from[1], z - from[2]];
    const t = d[0] * down[0] + d[1] * down[1] + d[2] * down[2];
    if (t < 0.3 || t > long * 1.2) continue;
    const r = Math.hypot(d[0] - down[0] * t, d[1] - down[1] * t, d[2] - down[2] * t) / (wide * (0.12 + (0.88 * t) / long));
    if (r > 1.25) continue;
    const e = glow * 0.8 * Math.min(1, (1.25 - r) / 0.6) * Math.max(0.12, -(n[0] * down[0] + n[1] * down[1] + n[2] * down[2]));
    for (let c = 0; c < 3; c++) sum[c] += color[c] * e;
  }
  put(mesh, v, ...sum);
}
