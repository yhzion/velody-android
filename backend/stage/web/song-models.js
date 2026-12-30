// Real 3D models for a song's props, beside the page. The worker keeps building the original shapes first; when a
// model is there, this replaces one shape with the model in the same place, and when it is not, the shape stays.
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import { group, STRIDE } from './forms.js';

const MOST = 2; // models in flight at once
const manager = new THREE.LoadingManager();
manager.setURLModifier((url) => {
  if (!url.startsWith('data:') && new URL(url, location.href).origin !== location.origin) throw new Error('Non-local model resource');
  return url;
});
const loader = new GLTFLoader(manager).setMeshoptDecoder(MeshoptDecoder);

const encode = (v) => Math.min(65535, Math.max(0, Math.sqrt(Math.max(0, v) / 8) * 65535));

/** A GLB as triangles in its own measure: position, normal, way over the face, and how its material is known. */
function extract(gltf) {
  const scene = gltf.scene;
  scene.updateMatrixWorld(true);
  const pool = [];
  const tris = [];
  const normal = new THREE.Matrix3();
  const mats = new Map();
  scene.traverse((o) => {
    if (!o.isMesh || o.isSkinnedMesh || !o.geometry?.attributes?.position) return;
    const material = Array.isArray(o.material) ? o.material[0] : o.material;
    if (!material) return;
    let mat = mats.get(material);
    if (!mat) {
      const [r, g, b] = material.color ? [material.color.r, material.color.g, material.color.b] : [0.8, 0.8, 0.8];
      mat = {
        k: material.metalness > 0.5 ? 7 : material.transmission > 0 || material.transparent ? 6 : 2,
        shine: Math.round((1 - (material.roughness ?? 0.7)) * 255),
        rgb: [Math.round(r * 255), Math.round(g * 255), Math.round(b * 255)],
      };
      mats.set(material, mat);
    }
    const { position, normal: normals, uv } = o.geometry.attributes;
    const first = pool.length;
    normal.getNormalMatrix(o.matrixWorld);
    for (let i = 0; i < position.count; i++) {
      const n = [normals?.getX(i) ?? 0, normals?.getY(i) ?? 1, normals?.getZ(i) ?? 0];
      const [nx, ny, nz] = [n[0] * normal.elements[0] + n[1] * normal.elements[3] + n[2] * normal.elements[6],
        n[0] * normal.elements[1] + n[1] * normal.elements[4] + n[2] * normal.elements[7],
        n[0] * normal.elements[2] + n[1] * normal.elements[5] + n[2] * normal.elements[8]];
      const l = Math.hypot(nx, ny, nz) || 1;
      pool.push({ p: [position.getX(i), position.getY(i), position.getZ(i)], n: [nx / l, ny / l, nz / l], uv: uv ? [uv.getX(i), uv.getY(i)] : [0, 0], mat });
    }
    const index = o.geometry.index;
    const count = index ? index.count : position.count;
    const at = (j) => first + (index ? index.getX(j) : j);
    for (let j = 0; j + 2 < count; j += 3) tris.push([at(j), at(j + 1), at(j + 2)]);
  });
  if (!tris.length) throw new Error('no geometry');
  return { pool, tris };
}

export class SongModels {
  constructor(onReady, onRelease) {
    this.onReady = onReady;
    this.onRelease = onRelease;
    this.gen = 0;
    this.keys = new Map();
    this.models = new Map();
    this.queue = [];
    this.active = 0;
  }

  reset() {
    this.gen++;
    this.queue.length = 0;
  }

  /** One placement the worker built as a shape. The model, when it comes, takes the shape's place; when it does not, the shape comes back. */
  request(set, placement) {
    const gen = this.gen;
    this.resolve(placement.name).then((key) => {
      if (gen !== this.gen) return;
      if (!key) return this.onRelease(set, placement);
      this.model(key).then((model) => {
        if (gen !== this.gen) return;
        try { this.onReady(set, placement, this.pack(model, placement, key)); } catch { this.onRelease(set, placement); }
      }, () => this.onRelease(set, placement));
    }, () => this.onRelease(set, placement));
  }

  resolve(name) {
    let pending = this.keys.get(name);
    if (!pending) {
      pending = fetch(`/simready/props/${name}`, { mode: 'same-origin', redirect: 'error', cache: 'no-store' })
        .then((r) => (r.ok && r.status !== 204 ? r.json() : {})).then((all) => all?.[name] ?? null).catch(() => null);
      this.keys.set(name, pending);
    }
    return pending;
  }

  model(key) {
    let pending = this.models.get(key);
    if (!pending) {
      pending = this.enqueue(async () => {
        const response = await fetch(`/media/materials/${key}`, { mode: 'same-origin', redirect: 'error' });
        if (!response.ok) throw new Error(`model ${response.status}`);
        return extract(await loader.parseAsync(await response.arrayBuffer(), ''));
      });
      this.models.set(key, pending);
      pending.catch(() => { if (this.models.get(key) === pending) this.models.delete(key); });
    }
    return pending;
  }

  enqueue(fn) {
    return new Promise((resolve, reject) => {
      this.queue.push({ fn, resolve, reject });
      this.pump();
    });
  }

  pump() {
    while (this.active < MOST && this.queue.length) {
      const job = this.queue.shift();
      this.active++;
      job.fn().then(job.resolve, job.reject).finally(() => { this.active--; this.pump(); });
    }
  }

  /** The model in the place of a shape: its foot on the ground, its front turned as the shape was, as large as the shape. */
  pack(model, placement, key) {
    const { pool, tris } = model;
    let min = [Infinity, Infinity, Infinity], max = [-Infinity, -Infinity, -Infinity];
    for (const v of pool) for (let c = 0; c < 3; c++) { min[c] = Math.min(min[c], v.p[c]); max[c] = Math.max(max[c], v.p[c]); }
    const height = max[1] - min[1];
    const radius = Math.max((max[0] - min[0]) / 2, (max[2] - min[2]) / 2);
    if (!(height > 0) || !(radius > 0)) throw new Error('empty bounds');
    const scale = Math.min((placement.high * placement.size) / height, (placement.r * placement.size) / radius);
    const [cx, cz] = [(min[0] + max[0]) / 2, (min[2] + max[2]) / 2];
    const [yaw, x, y, z] = [placement.yaw ?? 0, placement.x, placement.y ?? 0, placement.z];
    const [c, s] = [Math.cos(yaw), Math.sin(yaw)];
    const ordered = tris.slice().sort((a, b) => group(pool[a[0]].mat.k) - group(pool[b[0]].mat.k));
    const n = ordered.length * 3;
    const bytes = new Uint8Array(n * STRIDE);
    const f = new Float32Array(bytes.buffer);
    const b = new Int8Array(bytes.buffer);
    const u16 = new Uint16Array(bytes.buffer);
    const runs = [0, 0, 0];
    const sun = placement.light?.sun ?? [0, 1, 0];
    const fill = placement.light?.fill ?? [0.2, 0.2, 0.2];
    const box = [Infinity, Infinity, Infinity, -Infinity, -Infinity, -Infinity];
    let v = 0;
    for (const tri of ordered) for (const j of tri) {
      const src = pool[j];
      const dx = (src.p[0] - cx) * scale, dz = (src.p[2] - cz) * scale;
      const p = [x + c * dx + s * dz, y + (src.p[1] - min[1]) * scale, z - s * dx + c * dz];
      const [nx, nz] = [c * src.n[0] + s * src.n[2], -s * src.n[0] + c * src.n[2]];
      const o = v * STRIDE;
      f[o >> 2] = p[0]; f[o >> 2 + 1] = p[1]; f[o >> 2 + 2] = p[2];
      const nl = Math.hypot(nx, src.n[1], nz) || 1;
      b[o + 12] = Math.round((nx / nl) * 127); b[o + 13] = Math.round((src.n[1] / nl) * 127); b[o + 14] = Math.round((nz / nl) * 127);
      bytes[o + 16] = src.mat.rgb[0]; bytes[o + 17] = src.mat.rgb[1]; bytes[o + 18] = src.mat.rgb[2];
      bytes[o + 20] = src.mat.k; bytes[o + 21] = 0; bytes[o + 22] = src.mat.shine; bytes[o + 23] = 128;
      f[o >> 2 + 6] = src.uv[0]; f[o >> 2 + 7] = src.uv[1];
      const d = Math.max(0, (nx / nl) * sun[0] + (src.n[1] / nl) * sun[1] + (nz / nl) * sun[2]);
      const q = (o + 32) >> 1;
      u16[q] = encode(fill[0] * 0.5 + d * 0.7); u16[q + 1] = encode(fill[1] * 0.5 + d * 0.7); u16[q + 2] = encode(fill[2] * 0.5 + d * 0.7); u16[q + 3] = 65535;
      runs[group(src.mat.k)]++;
      for (let k = 0; k < 3; k++) { box[k] = Math.min(box[k], p[k]); box[k + 3] = Math.max(box[k + 3], p[k]); }
      v++;
    }
    return { bytes, n, runs, box, moves: placement.moves ?? null, back: !!placement.back, key, pieceId: placement.id };
  }
}
