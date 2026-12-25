import assert from 'node:assert/strict';
import { boxes } from '../../backend/stage/web/forms.js';
import { around } from '../../backend/stage/web/obstacles.js';

const stone = (w, h, d, { x = 0, y = 0, z = 0, yaw = 0, kind = 'block', tilt = 0 } = {}) =>
  boxes({ x, y, z, yaw, parts: [{ kind, matter: 'wood', x: 0, y: 0, z: 0, w, h, d, tilt }] }, { wood: { glow: 0 } });
const rate = 30;
const path = (speed = 3, radius = 1) => Float64Array.from({ length: 301 * 5 }, (_, i) =>
  i % 5 === 0 ? (Math.floor(i / 5) - 150) * speed / rate : i % 5 === 3 ? radius : 0);
const plan = (p, stones, only) => around(p, stones, { rate, only });
const track = (p, k) => p.filter((_, i) => i % 5 === k);
const high = stone(1.1, 3, 1.2);
const low = stone(0.9, 0.75, 2);
const stable = (p, stones) => {
  const before = p.slice();
  assert.deepEqual(plan(p, stones), []);
  assert.deepEqual(p, before);
};
for (const free of [[], stone(1, 2, 1, { z: 2 }), stone(5, 5, 1, { kind: 'arch', yaw: Math.PI / 2 }),
  stone(3, 1, 3, { y: 3.2 }), [{ ...high[0], till: 100 }], [{ ...high[0], from: 200 }]]) stable(path(), free);
for (const obstacles of [high, stone(3, 0.6, 1), stone(1, 2.5, 1, { yaw: 0.52 }), stone(0.9, 2, 1, { tilt: 12 }),
  [...high, ...stone(0.7, 2, 1, { x: 3, z: 0.25 })], [...high, ...stone(4, 3, 1, { z: 2.3 })]]) {
  const p = path();
  const [event] = plan(p, obstacles);
  assert.equal(event.how, 'round');
  assert.equal(event.stone, obstacles[0]);
  const z = track(p, 2);
  assert(Math.abs(z[150]) > 0.7 && z[130] * z[150] > 0, 'she starts the turn before the object');
  assert(z[0] === 0 && z.at(-1) === 0 && z.every((v) => v * z[150] >= 0));
  assert(z.every((v, i) => !i || Math.abs(v - z[i - 1]) * rate <= 3));
  assert(track(p, 4).every((v) => v === 0) && track(p, 3).every((v) => v === 1));
  if (obstacles.at(-1).z > 2) assert(z[150] < 0, 'take the unblocked side');
  const again = path();
  plan(again, obstacles);
  assert.deepEqual(again, p);
  stable(p, obstacles);
}
for (const only of [null, 'over']) {
  const p = path();
  const [event] = plan(p, low, only);
  assert.equal(event.how, 'over');
  const air = track(p, 4);
  assert.equal(air[event.from], 0);
  assert.equal(air[event.to], 0);
  assert(air[event.from + 1] < 0.1 && air[event.to - 1] < 0.1);
  assert(Math.max(...air) <= 1.6);
  for (let i = 0; i < air.length; i++) {
    assert(air[i] >= 0 && (Math.abs(p[i * 5]) > 0.8 || air[i] >= 0.90));
    if (i) assert(i <= 150 ? air[i] >= air[i - 1] : air[i] <= air[i - 1]);
  }
  assert.deepEqual(p.filter((_, i) => i % 5 !== 4), path().filter((_, i) => i % 5 !== 4));
  stable(p, low);
}
const blocked = path();
assert.equal(plan(blocked, [...low, ...stone(3, 1, 4, { y: 3.18 })], 'over')[0].how, 'stuck');
assert.equal(plan(blocked, high, 'over')[0].how, 'stuck');
assert.equal(plan(blocked, stone(9, 6, 15))[0].how, 'stuck');
assert.deepEqual(blocked, path());
assert.equal(plan(path(0), low)[0].how, 'round', 'standing still must not cause an endless jump');
const fast = path(90);
assert.equal(plan(fast, stone(0.05, 0.35, 1, { x: 1.5 }))[0].how, 'over', 'a thin obstacle between samples must count');
console.log('clear, arch, time gates, tilted solids, clustered detour, speed, jump, landing, ceiling, trapped path and between-row crossing OK');
