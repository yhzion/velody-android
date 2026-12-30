// A song never waits for a prop. The original shape stays on the card until a complete model can take its place.
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import { KINDS, Mesh, placed, STRIDE } from './forms.js';

const CORNERS = 512000; // at most 20 MiB of model vertices per scene, including repeated props
const local = new THREE.LoadingManager().setURLModifier((url) => {
  if (!url.startsWith('blob:') || new URL(url).origin !== location.origin) throw new Error('Expected embedded GLB resources');
  return url;
});
const loader = new GLTFLoader(local).setMeshoptDecoder(MeshoptDecoder);

function geometry(scene) {
  const bounds = new THREE.Box3();
  const parts = [];
  let n = 0;
  scene.updateMatrixWorld(true);
  scene.traverseVisible((o) => {
    if (!o.isMesh) return;
    const { geometry, material } = o;
    if (o.isSkinnedMesh || o.isInstancedMesh || Array.isArray(material)) throw new Error('Expected a static prop');
    const { position, normal, uv } = geometry.attributes;
    const count = geometry.index?.count ?? position.count;
    n += count;
    if (count % 3 || n > CORNERS) throw new Error('Invalid or oversized mesh');
    const kind = material.metalness > 0.5 ? 'metal' : material.transmission > 0 || material.transparent ? 'glass' : 'plaster';
    const { r, g, b } = material.color.clone().convertLinearToSRGB();
    const matter = { k: KINDS.indexOf(kind), r, g, b, shine: 1 - material.roughness, glow: 0 };
    const world = o.matrixWorld;
    const normals = new THREE.Matrix3().getNormalMatrix(world);
    const p = new THREE.Vector3();
    const points = new Float32Array(position.count * 6);
    for (let i = 0; i < position.count; i++) {
      p.fromBufferAttribute(position, i).applyMatrix4(world).toArray(points, i * 6);
      bounds.expandByPoint(p);
      if (normal) p.fromBufferAttribute(normal, i).applyNormalMatrix(normals);
      else p.set(0, 1, 0);
      p.toArray(points, i * 6 + 3);
    }
    parts.push({ points, uv, matter, count, index: geometry.index });
  });
  const size = bounds.getSize(new THREE.Vector3());
  const wide = Math.max(size.x, size.z);
  if (!n || !(size.y > 0 && wide > 0) || !Number.isFinite(size.y + wide)) throw new Error('Empty model');
  const foot = bounds.getCenter(new THREE.Vector3());
  return { parts, n, high: size.y, r: wide / 2, origin: { x: -foot.x, y: -bounds.min.y, z: -foot.z } };
}

function pack(model, item, light) {
  const scale = item.size * Math.min(item.high / model.high, item.r / model.r);
  if (!(scale > 0) || !Number.isFinite(scale)) throw new Error('Invalid placement');
  const mesh = new Mesh(model.n);
  mesh.at = placed(model.origin, { ...item, size: scale });
  const box = [Infinity, Infinity, Infinity, -Infinity, -Infinity, -Infinity];
  for (const { points, uv, matter, count, index } of model.parts) {
    mesh.of(matter, item.seed);
    for (let j = 0; j < count; j++) {
      const i = index ? index.getX(j) : j;
      const a = i * 6;
      const v = mesh.corner(points[a], points[a + 1], points[a + 2], points[a + 3], points[a + 4], points[a + 5], uv?.getX(i) ?? 0, uv?.getY(i) ?? 0);
      const o = v * STRIDE;
      const sky = Math.max(0, 0.35 + mesh.b[o + 13] / 254) ** 0.55;
      for (let c = 0; c < 3; c++) {
        const x = mesh.f[(o >> 2) + c];
        box[c] = Math.min(box[c], x);
        box[c + 3] = Math.max(box[c + 3], x);
        const ambient = (light.low[c] * (1 - sky) + light.top[c] * sky) * 0.6 + light.fill[c];
        mesh.s[(o >> 1) + 16 + c] = Math.min(65535, Math.sqrt(ambient / 8) * 65535);
      }
      mesh.s[(o >> 1) + 19] = 65535;
    }
  }
  if (!box.every(Number.isFinite)) throw new Error('Invalid geometry');
  return { bytes: mesh.bytes, n: mesh.n, runs: mesh.part(), box };
}

export class SongModels {
  constructor() {
    this.keys = new Map();
    this.models = new Map();
    this.queue = [];
    this.active = 0;
  }

  reset() {
    this.controller?.abort();
    this.controller = new AbortController();
    this.keys.clear();
    this.models.clear();
    for (const job of this.queue.splice(0)) job.resolve(null);
  }

  forget(set) {
    for (const [key, entry] of this.models) {
      entry.sets.delete(set);
      if (!entry.sets.size) this.models.delete(key);
    }
  }

  async request(set, { id, model: item, moves, back }) {
    const { name } = item;
    if (!/^[a-zA-Z0-9_][a-zA-Z0-9_-]{0,63}$/.test(name)) return;
    const { signal } = this.controller;
    try {
      if (!this.keys.has(name)) {
        const request = this.fetch(`/simready/props/${name}`, signal).then(async (r) => r.status === 200 ? (await r.json())[name] : null);
        this.keys.set(name, request);
      }
      const key = await this.keys.get(name);
      if (set.disposed || signal.aborted || !/^3d-[0-9a-f]{12}\.glb$/.test(key)) return;
      let entry = this.models.get(key);
      if (!entry) {
        const sets = new Set();
        const pending = new Promise((resolve) => this.queue.push({ key, sets, signal, resolve }));
        entry = { sets, pending };
        this.models.set(key, entry);
      }
      entry.sets.add(set);
      this.pump();
      const model = await entry.pending;
      if (!model || set.disposed || signal.aborted || (set.modelCorners ?? 0) + model.n > CORNERS) return;
      const packed = pack(model, item, set.scene.weather);
      set.piece({ ...packed, key, id, moves, back, lit: true });
      set.modelCorners = (set.modelCorners ?? 0) + model.n;
    } catch { /* No replacement: keep drawing the worker's mesh. */ }
  }

  fetch(url, signal) {
    return fetch(url, { mode: 'same-origin', redirect: 'error', cache: 'no-store', signal: AbortSignal.any([signal, AbortSignal.timeout(12000)]) });
  }

  async pump() {
    if (this.active >= 2) return;
    this.active++;
    try {
      while (this.queue.length) {
        const { key, signal, sets, resolve } = this.queue.shift();
        let model = null;
        try {
          if (!sets.size) continue;
          const response = await this.fetch(`/media/materials/${key}`, signal);
          if (!response.ok || !sets.size) continue;
          const gltf = await loader.parseAsync(await response.arrayBuffer(), '');
          if (sets.size && !signal.aborted) model = geometry(gltf.scene);
        } catch { /* Missing or unreadable model. */ }
        finally { resolve(model); }
      }
    } finally { this.active--; }
  }
}
