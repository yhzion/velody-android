// A song never waits for a prop. The original shape stays on the card until a complete model can take its place.
// Here a model is read and made light (thin.js); space.js keeps one of each kind on the graphics card and draws it wherever it stands.
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import { placed } from './forms.js';

const READ = 2.5e6; // triangles: more than that a phone does not even read
const MOST = 8000; // triangles wanted of one prop, whose colours carry the detail; one of very many pieces keeps more
const SCENE = 500000; // triangles of all props of a scene, every place where one stands counted
const SIDE = { base: 512, orm: 256, glow: 256 }; // texels of the longer side of a picture
const local = new THREE.LoadingManager().setURLModifier((url) => {
  if (!url.startsWith('blob:') || new URL(url).origin !== location.origin) throw new Error('Expected embedded GLB resources');
  return url;
});
const loader = new GLTFLoader(local).setMeshoptDecoder(MeshoptDecoder);

/** Gives the page a picture in between when a long piece of work has held it up; asked every few thousand steps. */
function breather() {
  let since = performance.now();
  return async () => {
    if (performance.now() - since < 8) return;
    await new Promise((ok) => setTimeout(ok));
    since = performance.now();
  };
}

/** The meshes of a model in its own metres, those of one material in one piece: {parts: [{corners, indices, material}], high, r, origin}. */
async function read(scene) {
  const breath = breather();
  const bounds = new THREE.Box3();
  const kinds = new Map(); // material -> its meshes
  let triangles = 0;
  scene.updateMatrixWorld(true);
  scene.traverseVisible((o) => {
    if (!o.isMesh) return;
    const { geometry, material } = o;
    if (o.isSkinnedMesh || o.isInstancedMesh || Array.isArray(material)) throw new Error('Expected a static prop');
    const count = geometry.index?.count ?? geometry.attributes.position.count;
    triangles += count / 3;
    if (count % 3 || triangles > READ) throw new Error('Invalid or oversized mesh');
    kinds.get(material)?.push(o) ?? kinds.set(material, [o]);
  });
  const p = new THREE.Vector3();
  const uvAt = new THREE.Vector2();
  const parts = [];
  for (const [material, meshes] of kinds) {
    let [n, m] = [0, 0];
    for (const { geometry } of meshes) {
      n += geometry.attributes.position.count;
      m += geometry.index?.count ?? geometry.attributes.position.count;
    }
    const corners = new Float32Array(n * 8);
    const indices = new Uint32Array(m);
    const map = material.map;
    map?.updateMatrix(); // a texture may use only a part of its picture, or repeat it
    let [first, k] = [0, 0];
    for (const { geometry, matrixWorld } of meshes) {
      const { position, normal, uv } = geometry.attributes;
      const turned = new THREE.Matrix3().getNormalMatrix(matrixWorld);
      for (let i = 0; i < position.count; i++) {
        if (!(i & 4095)) await breath();
        const at = (first + i) * 8;
        p.fromBufferAttribute(position, i).applyMatrix4(matrixWorld).toArray(corners, at);
        bounds.expandByPoint(p);
        if (normal) p.fromBufferAttribute(normal, i).applyNormalMatrix(turned);
        else p.set(0, 1, 0);
        p.toArray(corners, at + 3);
        if (!uv) continue;
        uvAt.fromBufferAttribute(uv, i);
        if (map) uvAt.applyMatrix3(map.matrix);
        uvAt.toArray(corners, at + 6);
      }
      const count = geometry.index?.count ?? position.count;
      for (let i = 0; i < count; i++) {
        if (!(i & 16383)) await breath();
        indices[k++] = first + (geometry.index ? geometry.index.getX(i) : i);
      }
      first += position.count;
    }
    parts.push({ corners, indices, material });
  }
  const size = bounds.getSize(new THREE.Vector3());
  const wide = Math.max(size.x, size.z);
  if (!parts.length || !(size.y > 0 && wide > 0) || !Number.isFinite(size.y + wide)) throw new Error('Empty model');
  const foot = bounds.getCenter(new THREE.Vector3());
  return { parts, high: size.y, r: wide / 2, origin: { x: -foot.x, y: -bounds.min.y, z: -foot.z } };
}

/** What the shader needs of a material. Its pictures are made small; those of the loaded file are closed by the caller. */
async function look(material) {
  const small = (texture, side) => {
    const image = texture?.image;
    if (!image) return null;
    const k = Math.min(1, side / Math.max(image.width, image.height));
    return createImageBitmap(image, { resizeWidth: Math.max(1, Math.round(image.width * k)), resizeHeight: Math.max(1, Math.round(image.height * k)), resizeQuality: 'high', premultiplyAlpha: 'none', colorSpaceConversion: 'none' });
  };
  const glows = material.emissive && Math.max(material.emissive.r, material.emissive.g, material.emissive.b) * material.emissiveIntensity > 0;
  const [base, orm, glow] = await Promise.all([small(material.map, SIDE.base), small(material.roughnessMap, SIDE.orm), glows ? small(material.emissiveMap, SIDE.glow) : null]);
  const k = Math.min(material.emissiveIntensity ?? 0, 1.5);
  return {
    base, orm, glow,
    color: [material.color.r, material.color.g, material.color.b],
    light: glows ? [material.emissive.r * k, material.emissive.g * k, material.emissive.b * k] : [0, 0, 0],
    metal: material.metalness ?? 0, rough: material.roughness ?? 1,
    clear: material.transmission > 0 || material.transparent ? 1 : 0,
  };
}

const closed = (model) => {
  for (const part of model.parts) for (const image of [part.base, part.orm, part.glow]) image?.close();
};

/** Where one of a model stands: the rows of its matrix and the box around it. */
function stood(model, item) {
  const scale = item.size * Math.min(item.high / model.high, item.r / model.r);
  if (!(scale > 0) || !Number.isFinite(scale)) throw new Error('Invalid placement');
  const m = placed(model.origin, { ...item, size: scale });
  const [reach, high] = [model.r * scale * Math.SQRT2, model.high * scale];
  return { at: [m[0], m[1], m[2], m[9], m[3], m[4], m[5], m[10], m[6], m[7], m[8], m[11]], box: [item.x - reach, item.y, item.z - reach, item.x + reach, item.y + high, item.z + reach] };
}

export class SongModels {
  constructor() {
    this.keys = new Map();
    this.models = new Map();
    this.queue = [];
    this.active = 0;
    this.asked = new Map(); // to the thinner: id -> answer
    this.serial = 0;
    this.own = new Map(); // a song's own things that the server has made from a photo: name -> file
    this.lacking = []; // what stands as its drawn shape, because there was no model for it yet
  }

  /** Models that came while the song goes on take their shapes' places. */
  know(made) {
    for (const [name, key] of Object.entries(made)) this.own.set(name, key);
    const lacking = this.lacking;
    this.lacking = [];
    for (const [set, data] of lacking) if (!set.disposed) this.request(set, data);
  }

  reset() {
    this.controller?.abort();
    this.controller = new AbortController();
    this.keys.clear();
    for (const entry of this.models.values()) entry.pending.then((model) => model && closed(model));
    this.models.clear();
    this.lacking = [];
    for (const job of this.queue.splice(0)) job.resolve(null);
  }

  forget(set) {
    this.lacking = this.lacking.filter(([other]) => other !== set);
    for (const [key, entry] of this.models) {
      entry.sets.delete(set);
      if (entry.sets.size) continue;
      this.models.delete(key);
      entry.pending.then((model) => model && closed(model));
    }
  }

  async request(set, { id, model: item, moves, back }) {
    const { name } = item;
    if (!/^[a-zA-Z0-9_][a-zA-Z0-9_-]{0,63}$/.test(name)) return;
    const { signal } = this.controller;
    try {
      if (!this.own.has(name) && !this.keys.has(name)) {
        const request = this.fetch(`/simready/props/${name}`, signal).then(async (r) => r.status === 200 ? (await r.json())[name] : null);
        this.keys.set(name, request);
      }
      const key = this.own.get(name) ?? await this.keys.get(name);
      if (set.disposed || signal.aborted) return;
      if (!/^3d-[0-9a-f]{12}\.glb$/.test(key)) return void this.lacking.push([set, { id, model: item, moves, back }]);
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
      if (!model || set.disposed || signal.aborted || (set.propTriangles ?? 0) + model.triangles > SCENE) return;
      if (set.stand({ ...stood(model, item), id, key, model, moves, back })) set.propTriangles = (set.propTriangles ?? 0) + model.triangles;
    } catch (e) {
      if (!signal.aborted) console.warn('stage prop', name, e.message || e); // the shape stays
    }
  }

  fetch(url, signal) {
    return fetch(url, { mode: 'same-origin', redirect: 'error', cache: 'no-store', signal: AbortSignal.any([signal, AbortSignal.timeout(12000)]) });
  }

  /** The thinner works beside the page; if it cannot, the shapes stay. */
  thin(parts, most) {
    if (!this.thinner) {
      this.thinner = new Worker(new URL('thin.js', import.meta.url), { type: 'module' });
      this.thinner.onmessage = ({ data }) => {
        const answer = this.asked.get(data.id);
        this.asked.delete(data.id);
        if (data.why) answer.reject(new Error(data.why));
        else answer.resolve(data.parts);
      };
      this.thinner.onerror = () => {
        for (const answer of this.asked.values()) answer.reject(new Error('the thinner failed'));
        this.asked.clear();
        this.thinner.terminate();
        this.thinner = null;
      };
    }
    const id = ++this.serial;
    return new Promise((resolve, reject) => {
      this.asked.set(id, { resolve, reject });
      this.thinner.postMessage({ id, parts, most }, parts.flatMap((p) => [p.corners.buffer, p.indices.buffer]));
    });
  }

  async make(bytes) {
    const gltf = await loader.parseAsync(bytes, '');
    const textures = new Set();
    gltf.scene.traverse((o) => {
      for (const value of Object.values(o.material ?? {})) if (value?.isTexture) textures.add(value);
    });
    try {
      const { parts, ...shape } = await read(gltf.scene);
      const looks = parts.map((p) => p.material);
      const thinned = await this.thin(parts.map(({ corners, indices }) => ({ corners, indices })), MOST);
      const out = [];
      for (const [k, mesh] of thinned.entries()) if (mesh) out.push({ ...mesh, ...(await look(looks[k])) });
      return { ...shape, parts: out, triangles: out.reduce((n, p) => n + p.indices.length / 3, 0) };
    } finally {
      for (const texture of textures) texture.source.data?.close?.();
    }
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
          if (!response.ok) throw new Error(`HTTP ${response.status}`);
          if (sets.size) model = await this.make(await response.arrayBuffer());
          if (model && signal.aborted) {
            closed(model);
            model = null;
          }
        } catch (e) {
          if (!signal.aborted) console.warn('stage prop', key, e.message || e);
        } finally { resolve(model); }
      }
    } finally { this.active--; }
  }
}
