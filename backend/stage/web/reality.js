// The reality view of the way: what the camera sees (backend/stage/eyes.py), standing in 3D on the map around him, with his own car (or
// himself) in its midst. His surroundings are the camera's own picture laid out in depth (surface.js, #480); what he has passed stays at
// the roadside beside and behind him. Until they come, and without the service that makes them, simple figures stand for cars, people,
// cycles, traffic lights with the lamp that burns, and lane lines. A layer of its own in the map (MapLibre custom layer, drawn by
// three.js), in metres: x to his right, z behind him, turned to where he heads.

import * as THREE from 'three';
import { surfaceMesh } from './surface.js';

const TURN = Math.PI / 180;
const LAMPS = ['red', 'yellow', 'green'];
const LAMP_COLOUR = { red: 0xff3b30, yellow: 0xffc400, green: 0x2ee59d };
const EASE_MS = 180; // a thing glides to where it was seen last, so that six pictures a second look like a drive
const FRESH_MS = 2500; // surroundings older than this make way for the figures again
const KEEP_M = 8; // so far apart are the pictures that stay behind him
const KEPT = 5;
const GONE_M = 40; // farther behind than this nothing of a picture is left to see
const PATH_M = 60; // of the way ahead that is laid on the road of his surroundings
const ASPHALT = 0x55575f;
const DAY = 0x9db8d8; // the sky of surroundings in which none is seen: a tunnel, a narrow street
const WHITE = new THREE.Color(0xffffff);

const metresBetween = ([lon, lat], [toLon, toLat]) => [(toLon - lon) * 111195 * Math.cos(lat * TURN), (toLat - lat) * 111195]; // east, north

function discard(shown) {
  shown.mesh.removeFromParent();
  shown.mesh.geometry.dispose();
  shown.mesh.material.map?.dispose();
  shown.mesh.material.dispose();
}

const paints = new Map();
function paint(colour, glow = 0) {
  const key = `${colour}/${glow}`;
  if (!paints.has(key)) paints.set(key, new THREE.MeshLambertMaterial({ color: colour, emissive: colour, emissiveIntensity: glow }));
  return paints.get(key);
}

function part(group, geometry, colour, x, y, z, glow) {
  const mesh = new THREE.Mesh(geometry, paint(colour, glow));
  mesh.position.set(x, y, z);
  group.add(mesh);
  return mesh;
}

const box = (w, h, d) => new THREE.BoxGeometry(w, h, d);
const wheel = new THREE.CylinderGeometry(0.34, 0.34, 0.24, 14).rotateZ(Math.PI / 2);

/** A vehicle that faces -z: a body, a cabin with dark windows, wheels and lamps behind. */
function vehicle(width, length, height, colour, cabin) {
  const g = new THREE.Group();
  part(g, box(width, height * 0.45, length), colour, 0, 0.35 + height * 0.22, 0, 0.12);
  part(g, box(width * 0.92, height * 0.42, length * cabin), 0x2a3050, 0, 0.35 + height * 0.65, length * (1 - cabin) * 0.18);
  part(g, box(width * 0.94, height * 0.07, length * cabin * 0.92), colour, 0, 0.35 + height * 0.89, length * (1 - cabin) * 0.18, 0.12);
  for (const x of [-width / 2, width / 2]) for (const z of [-length * 0.32, length * 0.32]) part(g, wheel, 0x14161f, x, 0.34, z);
  for (const x of [-width * 0.36, width * 0.36]) part(g, box(0.34, 0.12, 0.05), 0xff453a, x, 0.35 + height * 0.3, length / 2 + 0.02, 0.9);
  return g;
}

function person(colour, glow = 0.18) {
  const g = new THREE.Group();
  part(g, new THREE.CapsuleGeometry(0.24, 0.85, 6, 12), colour, 0, 0.78, 0, glow);
  part(g, new THREE.SphereGeometry(0.19, 14, 10), colour, 0, 1.62, 0, glow);
  return g;
}

function cycle(kind, rider) {
  const g = new THREE.Group();
  const ring = new THREE.TorusGeometry(0.33, kind === 'bicycle' ? 0.035 : 0.09, 8, 20).rotateY(Math.PI / 2);
  for (const z of [-0.55, 0.55]) part(g, ring, 0x9aa4d6, 0, 0.36, z, 0.2);
  part(g, box(0.08, kind === 'bicycle' ? 0.08 : 0.35, 1.1), 0xb9c2ee, 0, 0.6, 0, 0.2);
  if (rider) {
    const who = person(0xe8ecff);
    who.scale.setScalar(0.85);
    who.position.y = 0.35;
    g.add(who);
  }
  return g;
}

function signal(light) {
  const g = new THREE.Group();
  part(g, new THREE.CylinderGeometry(0.08, 0.08, 4.2, 8), 0x555d85, 0, 2.1, 0);
  part(g, box(0.5, 1.3, 0.3), 0x171a28, 0, 4.7, 0);
  LAMPS.forEach((name, i) => part(g, new THREE.SphereGeometry(0.15, 12, 10), LAMP_COLOUR[name], 0, 5.1 - i * 0.4, 0.14, name === light ? 1.4 : 0).visible = !light || name === light);
  return g;
}

const BUILDS = {
  car: () => vehicle(1.85, 4.4, 1.45, 0xd9def7, 0.55),
  truck: () => vehicle(2.4, 7.5, 2.9, 0xc3c9e8, 0.75),
  bus: () => vehicle(2.5, 11, 3.1, 0x8fd3c8, 0.92),
  motorcycle: (o) => cycle('motorcycle', o.rider),
  bicycle: (o) => cycle('bicycle', o.rider),
  person: () => person(0xf3e7c9),
  traffic_light: (o) => signal(o.light),
  stop_sign: () => {
    const g = new THREE.Group();
    part(g, new THREE.CylinderGeometry(0.06, 0.06, 2, 8), 0x8a90b0, 0, 1, 0);
    part(g, new THREE.CylinderGeometry(0.45, 0.45, 0.08, 8).rotateX(Math.PI / 2), 0xe5383b, 0, 2.35, 0, 0.6);
    return g;
  },
  dog: () => {
    const g = new THREE.Group();
    part(g, box(0.3, 0.35, 0.75), 0xd8b98a, 0, 0.45, 0, 0.15);
    return g;
  },
};

export class Reality {
  /** `maplibre`: the library, for the place on the globe of what is drawn; `night`: the sky of the map without surroundings. */
  constructor(maplibre, night, stands) {
    this.maplibre = maplibre;
    this.night = night;
    this.world = new THREE.Group(); // turned to where he heads
    this.things = new Map(); // id -> { mesh, look, x, z }
    this.lanes = new THREE.Group();
    this.figures = new THREE.Group(); // what stands for what the camera sees while there are no surroundings
    this.figures.add(this.lanes);
    this.world.add(this.figures);
    this.around = new THREE.Group(); // pictures in depth, each where it was taken: x east, z south of him
    this.front = null; // the newest: { mesh, spot, heading, sides }
    this.passed = []; // older ones, of which the roadside behind him is drawn
    this.behind = new THREE.Plane(new THREE.Vector3(0, 0, 1), 2); // cuts off what lies ahead of him
    this.route = null; // the way ahead on the road of his surroundings: { mesh, spot, heading: 0 }
    this.surfaced = -Infinity; // when the picture that stands was read
    this.stands = stands; // told when one does
    this.taken = this.stood = 0; // of the pictures given: the last, and the one that stands or was dropped
    this.tint = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
    this.me = null;
    this.walk = null;
    this.at = null; // { from, to, since, heading }
    const scene = new THREE.Scene();
    scene.add(new THREE.AmbientLight(0xaab4ff, 1.6));
    const sun = new THREE.DirectionalLight(0xffffff, 1.8);
    sun.position.set(-20, 40, 15);
    scene.add(sun, this.world, this.around);
    const camera = new THREE.Camera();
    this.shown = false;
    this.layer = {
      id: 'n-reality', type: 'custom', renderingMode: '3d',
      onAdd: (map, gl) => {
        this.map = map;
        this.renderer = new THREE.WebGLRenderer({ canvas: map.getCanvas(), context: gl, antialias: true });
        this.renderer.autoClear = false;
        this.renderer.localClippingEnabled = true;
      },
      render: (gl, args) => {
        if (!this.shown || !this.at) return;
        const { mercator, moving } = this.ease(performance.now());
        const s = mercator.meterInMercatorCoordinateUnits();
        const place = new THREE.Matrix4().makeTranslation(mercator.x, mercator.y, mercator.z).scale(new THREE.Vector3(s, -s, s))
          .multiply(new THREE.Matrix4().makeRotationX(Math.PI / 2));
        camera.projectionMatrix = new THREE.Matrix4().fromArray(args.defaultProjectionData.mainMatrix).multiply(place);
        this.renderer.resetState();
        this.renderer.render(scene, camera);
        if (moving) this.map.triggerRepaint();
      },
      onRemove: () => this.renderer.dispose(),
    };
  }

  /** Where he is and heads; `walk`: on foot, drawn as a man, else as a car. */
  self(at, walk) {
    const to = [at.lon, at.lat];
    const from = this.at ? this.spot(performance.now()) : to;
    this.at = { from, to, since: performance.now() };
    this.world.rotation.y = -at.heading * TURN;
    if (walk !== this.walk) {
      this.walk = walk;
      if (this.me) this.world.remove(this.me);
      this.me = walk ? person(0x4fd2ff, 0.7) : vehicle(1.85, 4.4, 1.45, 0x3fa9ff, 0.55);
      this.me.position.z = walk ? 0.4 : 1.9; // the camera is at the head of the car, or in his hand
      const glow = new THREE.Mesh(new THREE.RingGeometry(walk ? 0.45 : 2.4, walk ? 0.75 : 2.8, 48).rotateX(-Math.PI / 2),
        new THREE.MeshBasicMaterial({ color: 0x27b3ff, transparent: true, opacity: 0.55 }));
      glow.position.y = 0.03;
      this.me.add(glow);
      this.world.add(this.me);
    }
    this.map?.triggerRepaint();
  }

  spot(now) {
    const { from, to, since } = this.at;
    const t = Math.min(1, (now - since) / 1000);
    return [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
  }

  ease(now) {
    const step = Math.min(1, (now - (this.drawn ?? now)) / EASE_MS);
    this.drawn = now;
    let moving = now - this.at.since < 1000;
    for (const thing of this.things.values()) {
      const p = thing.mesh.position;
      p.x += (thing.x - p.x) * step;
      p.z += (thing.z - p.z) * step;
      moving ||= Math.abs(thing.x - p.x) + Math.abs(thing.z - p.z) > 0.05;
    }
    const spot = this.spot(now);
    for (const shown of [this.front, this.route, ...this.passed]) {
      if (!shown) continue;
      const [east, north] = metresBetween(spot, shown.spot);
      shown.mesh.position.set(east, 0, -north);
      shown.mesh.rotation.y = -shown.heading * TURN;
    }
    const heading = -this.world.rotation.y;
    this.behind.normal.set(-Math.sin(heading), 0, Math.cos(heading));
    this.figures.visible = !this.front;
    if (this.route) this.route.mesh.visible = !!this.front;
    return { mercator: this.maplibre.MercatorCoordinate.fromLngLat(spot, 0), moving };
  }

  /** Whether his surroundings stand around him. */
  surrounded() {
    return performance.now() - this.surfaced < FRESH_MS;
  }

  /** One picture as surroundings (tools/reality), placed where he was when the camera saw it (`made.at`). */
  surface(made) {
    if (!this.at) return;
    const { positions, uvs, index, sides, road, sky } = surfaceMesh(made, this.walk ? 1 : 2.5);
    if (!index.length) return this.expire(); // only sky or his own bonnet: what stood stays no longer than without any picture
    const taken = ++this.taken;
    const { lon, lat, heading } = made.at;
    const picture = new Image();
    picture.onload = () => {
      if (taken <= this.stood) return; // a newer one stands already, or he has left the view
      this.stood = taken;
      this.surfaced = performance.now();
      const geometry = new THREE.BufferGeometry();
      geometry.setAttribute('position', new THREE.BufferAttribute(positions, 3));
      geometry.setAttribute('uv', new THREE.BufferAttribute(uvs, 2));
      geometry.setIndex(new THREE.BufferAttribute(index, 1));
      const map = new THREE.Texture(picture);
      map.colorSpace = THREE.SRGBColorSpace;
      map.needsUpdate = true;
      const mesh = new THREE.Mesh(geometry, new THREE.MeshBasicMaterial({ map, side: THREE.DoubleSide }));
      mesh.frustumCulled = false;
      const old = this.front;
      this.front = { mesh, spot: [lon, lat], heading, sides };
      this.around.add(mesh);
      this.colours(picture, made, road, sky);
      this.paint();
      if (old) this.leave(old);
      this.stands?.();
      this.map?.triggerRepaint();
    };
    picture.src = `data:image/jpeg;base64,${made.picture}`;
  }

  /** Surroundings that no newer picture has followed make way for the figures. */
  expire() {
    if (this.front && !this.surrounded()) this.takeDown();
  }

  /** The colours of the ground and the sky that the camera sees: of each the middle one, so that lane paint and wires do not count. */
  colours(picture, { columns, rows }, road, sky) {
    Object.assign(this.tint.canvas, { width: columns, height: rows });
    this.tint.drawImage(picture, 0, 0, columns, rows);
    const pixels = this.tint.getImageData(0, 0, columns, rows).data;
    const middle = (points, otherwise) => {
      if (!points.length) return new THREE.Color(otherwise);
      const [r, g, b] = [0, 1, 2].map((part) => points.map((i) => pixels[4 * i + part]).sort((x, y) => x - y)[points.length >> 1] / 255);
      return new THREE.Color().setRGB(r, g, b, THREE.SRGBColorSpace);
    };
    this.seen = { ground: middle(road, ASPHALT), above: middle(sky, DAY) };
  }

  /** Those colours on the map, or the map's own night again. The ground is the map's background, which shows wherever the camera cannot
   * see: behind a car and under his own. */
  paint() {
    const map = this.map;
    if (!map) return;
    const seen = this.shown && this.front ? this.seen : null;
    if (!seen && !this.painted) return;
    this.background ??= map.getPaintProperty('background', 'background-color');
    const css = (colour) => `#${colour.getHexString()}`;
    map.setSky(seen ? { ...this.night, 'sky-color': css(seen.above), 'horizon-color': css(seen.above.clone().lerp(WHITE, 0.5)), 'fog-color': css(seen.ground) } : this.night);
    map.setPaintProperty('background', 'background-color', seen ? css(seen.ground) : this.background);
    map.getContainer().style.background = seen ? css(seen.ground) : ''; // and past the last piece of the map
    this.painted = !!seen;
  }

  /** The picture that was the newest until now: every few metres one stays behind him, cut to the roadside. */
  leave(old) {
    const last = this.passed.at(-1);
    if (!last || Math.hypot(...metresBetween(last.spot, old.spot)) >= KEEP_M) {
      old.mesh.geometry.setIndex(new THREE.BufferAttribute(old.sides, 1));
      old.mesh.material.clippingPlanes = [this.behind];
      this.passed.push(old);
    } else discard(old);
    while (this.passed.length > KEPT || (this.passed.length && Math.hypot(...metresBetween(this.passed[0].spot, this.front.spot)) > GONE_M)) discard(this.passed.shift());
  }

  /** Leave the view of his surroundings: what stands, and what is still being read. */
  forget() {
    this.stood = this.taken;
    this.takeDown();
  }

  takeDown() {
    this.surfaced = -Infinity;
    if (this.front) discard(this.front);
    this.passed.forEach(discard);
    this.front = null;
    this.passed = [];
    this.paint();
  }

  /** The way ahead, `[lon, lat]` from where he is: a lit band on the road of his surroundings, behind what stands on it. */
  path(line) {
    if (this.route) discard(this.route);
    const corners = [];
    let [ax, az] = [0, 0], length = 0;
    for (let i = 1; i < line.length && length < PATH_M; i++) {
      const [east, north] = metresBetween(line[0], line[i]);
      let [bx, bz] = [east, -north];
      const part = Math.hypot(bx - ax, bz - az) || 1;
      const keep = Math.min(1, (PATH_M - length) / part);
      bx = ax + (bx - ax) * keep, bz = az + (bz - az) * keep;
      const nx = ((bz - az) / (part * keep || 1)) * 0.6, nz = ((bx - ax) / (part * keep || 1)) * 0.6;
      const a = [ax - nx, 0.06, az + nz], b = [ax + nx, 0.06, az - nz], c = [bx - nx, 0.06, bz + nz], d = [bx + nx, 0.06, bz - nz];
      corners.push(...a, ...b, ...c, ...b, ...d, ...c);
      length += part;
      [ax, az] = [bx, bz];
    }
    const geometry = new THREE.BufferGeometry().setAttribute('position', new THREE.Float32BufferAttribute(corners, 3));
    const mesh = new THREE.Mesh(geometry, new THREE.MeshBasicMaterial({ color: 0x4fd2ff, transparent: true, opacity: 0.6, depthWrite: false, side: THREE.DoubleSide }));
    mesh.frustumCulled = false;
    this.around.add(mesh);
    this.route = { mesh, spot: line[0], heading: 0 };
  }

  /** What one picture of the camera has shown. */
  see({ objects = [], lanes = [] }) {
    this.expire();
    const seen = new Set();
    for (const o of objects) {
      if (!BUILDS[o.kind]) continue;
      seen.add(o.id);
      const look = `${o.kind}/${o.light ?? ''}/${o.rider ?? ''}`;
      let thing = this.things.get(o.id);
      if (!thing || thing.look !== look) {
        const mesh = BUILDS[o.kind](o);
        mesh.position.set(thing?.mesh.position.x ?? o.x, 0, thing?.mesh.position.z ?? -o.z);
        if (thing) this.figures.remove(thing.mesh);
        this.figures.add(mesh);
        this.things.set(o.id, (thing = { mesh, look }));
      }
      thing.x = o.x;
      thing.z = -o.z;
      thing.mesh.rotation.y = o.facing === 180 ? Math.PI : 0;
    }
    for (const [id, thing] of this.things) {
      if (seen.has(id)) continue;
      this.figures.remove(thing.mesh);
      this.things.delete(id);
    }
    for (const line of this.lanes.children) line.geometry.dispose();
    this.lanes.clear();
    for (const line of lanes) {
      const corners = [];
      for (let i = 1; i < line.length; i++) {
        const [ax, az] = line[i - 1], [bx, bz] = line[i];
        const length = Math.hypot(bx - ax, bz - az) || 1;
        const nx = ((bz - az) / length) * 0.09, nz = ((bx - ax) / length) * 0.09;
        const a = [ax - nx, 0.06, -(az + nz)], b = [ax + nx, 0.06, -(az - nz)], c = [bx - nx, 0.06, -(bz + nz)], d = [bx + nx, 0.06, -(bz - nz)];
        corners.push(...a, ...b, ...c, ...b, ...d, ...c);
      }
      const geometry = new THREE.BufferGeometry().setAttribute('position', new THREE.Float32BufferAttribute(corners, 3));
      this.lanes.add(new THREE.Mesh(geometry, new THREE.MeshBasicMaterial({ color: 0xdfe6ff, side: THREE.DoubleSide })));
    }
    this.map?.triggerRepaint();
  }

  show(on) {
    this.shown = on;
    this.drawn = undefined;
    this.paint();
    this.map?.triggerRepaint();
  }

  dispose() {
    this.things.clear();
    this.forget();
    if (this.route) discard(this.route);
  }
}
