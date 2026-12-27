// The reality view of the way: what the camera sees (backend/stage/eyes.py), standing in 3D on the map around him: cars, people,
// cycles, traffic lights with the lamp that burns, and the lane lines, with his own car (or himself) in their midst. A layer of its own
// in the map (MapLibre custom layer, drawn by three.js), in metres: x to his right, z behind him, turned to where he heads.

import * as THREE from 'three';

const TURN = Math.PI / 180;
const LAMPS = ['red', 'yellow', 'green'];
const LAMP_COLOUR = { red: 0xff3b30, yellow: 0xffc400, green: 0x2ee59d };
const EASE_MS = 180; // a thing glides to where it was seen last, so that six pictures a second look like a drive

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
  /** `maplibre`: the library, for the place on the globe of what is drawn. */
  constructor(maplibre) {
    this.maplibre = maplibre;
    this.world = new THREE.Group(); // turned to where he heads
    this.things = new Map(); // id -> { mesh, look, x, z }
    this.lanes = new THREE.Group();
    this.world.add(this.lanes);
    this.me = null;
    this.walk = null;
    this.at = null; // { from, to, since, heading }
    const scene = new THREE.Scene();
    scene.add(new THREE.AmbientLight(0xaab4ff, 1.6));
    const sun = new THREE.DirectionalLight(0xffffff, 1.8);
    sun.position.set(-20, 40, 15);
    scene.add(sun, this.world);
    const camera = new THREE.Camera();
    this.shown = false;
    this.layer = {
      id: 'n-reality', type: 'custom', renderingMode: '3d',
      onAdd: (map, gl) => {
        this.map = map;
        this.renderer = new THREE.WebGLRenderer({ canvas: map.getCanvas(), context: gl, antialias: true });
        this.renderer.autoClear = false;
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
    return { mercator: this.maplibre.MercatorCoordinate.fromLngLat(this.spot(now), 0), moving };
  }

  /** What one picture of the camera has shown. */
  see({ objects = [], lanes = [] }) {
    const seen = new Set();
    for (const o of objects) {
      if (!BUILDS[o.kind]) continue;
      seen.add(o.id);
      const look = `${o.kind}/${o.light ?? ''}/${o.rider ?? ''}`;
      let thing = this.things.get(o.id);
      if (!thing || thing.look !== look) {
        const mesh = BUILDS[o.kind](o);
        mesh.position.set(thing?.mesh.position.x ?? o.x, 0, thing?.mesh.position.z ?? -o.z);
        if (thing) this.world.remove(thing.mesh);
        this.world.add(mesh);
        this.things.set(o.id, (thing = { mesh, look }));
      }
      thing.x = o.x;
      thing.z = -o.z;
      thing.mesh.rotation.y = o.facing === 180 ? Math.PI : 0;
    }
    for (const [id, thing] of this.things) {
      if (seen.has(id)) continue;
      this.world.remove(thing.mesh);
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
    this.map?.triggerRepaint();
  }

  dispose() {
    this.things.clear();
  }
}
