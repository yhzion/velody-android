import assert from 'node:assert/strict';
import { weatherAt } from '../../backend/stage/web/space.js';

for (const intent of ['sweep', 'linger', 'build', 'reveal']) {
  const scene = { t: 40, end: 60, atmosphere: { kind: 'rain', shape: 'threads', intent, heading: -90, force: 0.8, peak: 0.4 } };
  const at = (t) => weatherAt(scene, t, {});
  for (const t of [44, 46, 47, 48, 49, 50, 52]) {
    const velocity = (at(t + 0.0001).dz - at(t - 0.0001).dz) / 0.0002;
    assert(velocity < 0 && Math.abs(velocity - at(t).wz) < 1e-6, `${intent} moves continuously to the left at ${t}`);
  }
  if (intent === 'sweep') assert(at(48).strength > at(46).strength && at(48).strength > at(50).strength);
  if (intent === 'build') assert(at(50).strength > at(46).strength);
  if (intent === 'reveal') assert(at(50).strength < at(46).strength);
  if (intent === 'linger') assert.equal(at(50).strength, at(46).strength);
  scene.atmosphere.heading = 90;
  assert(at(49).wz > 0);
}
