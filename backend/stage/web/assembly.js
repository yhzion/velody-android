// The lesson supplies geometry, not executable instructions. Each mark names one rigid group.
import * as T from 'three';

const palette = [0x22c7ba, 0xff9c38, 0x94b9e4, 0xc897e9, 0xf67d83, 0x9ad779, 0xdcc59f, 0x8195aa];
const rad = Math.PI / 180;
const axes = { X: 'x', Y: 'y', Z: 'z' };
const kinds = new Set(['box', 'ball', 'cylinder', 'cone', 'ring', 'gear']);
const coordinate = n => Number.isFinite(n) && Math.abs(n) <= 10;

function valid(part) {
  if (!part || typeof part.id !== 'string' || !/^[\w]{1,24}$/.test(part.id) || typeof part.label !== 'string' || !part.label.trim() || [...part.label].length > 12) return false;
  if (part.zoom !== undefined && (!Number.isFinite(part.zoom) || part.zoom < 1 || part.zoom > 2)) return false;
  if (part.motion !== undefined && (typeof part.motion !== 'string' || !/^(spin|slide)[XYZ]$/.test(part.motion))) return false;
  if (part.pivot !== undefined && (!Array.isArray(part.pivot) || part.pivot.length !== 3 || !part.pivot.every(coordinate))) return false;
  return Array.isArray(part.pieces) && part.pieces.length > 0 && part.pieces.length <= 64 && part.pieces.every(p =>
    Array.isArray(p) && p.length === 10 && kinds.has(p[0]) && p.slice(1, 7).every(coordinate) &&
    p.slice(4, 7).every(n => n >= (p[0] === 'ring' || p[0] === 'gear' ? 0.01 : 0.001)) && p.slice(7).every(a => Number.isFinite(a) && Math.abs(a) <= 360));
}

function geometry(kind) {
  switch (kind) {
    case 'box': return new T.BoxGeometry();
    case 'ball': return new T.SphereGeometry(0.5, 32, 16);
    case 'cylinder': return new T.CylinderGeometry(0.5, 0.5, 1, 36);
    case 'cone': return new T.ConeGeometry(0.5, 1, 36);
    case 'ring': return new T.TorusGeometry(0.45, 0.05, 12, 64).scale(1, 1, 10);
    case 'gear': {
      const outline = new T.Shape();
      for (let i = 0; i < 64; i++) {
        const a = i * Math.PI / 32;
        const r = i % 4 < 2 ? 0.5 : 0.415;
        if (!i) outline.moveTo(r, 0);
        else outline.lineTo(r * Math.cos(a), r * Math.sin(a));
      }
      const bore = new T.Path();
      bore.absarc(0, 0, 0.12, 0, Math.PI * 2, true);
      outline.holes.push(bore);
      return new T.ExtrudeGeometry(outline, { depth: 1, bevelEnabled: false }).translate(0, 0, -0.5);
    }
  }
}

export function assemble(data) {
  if (data.length > 40000) return null;
  let parts;
  try { parts = JSON.parse(data); } catch { return null; }
  if (!Array.isArray(parts) || parts.length < 2 || parts.length > 8 || !parts.every(valid) || new Set(parts.map(p => p.id)).size !== parts.length || parts.reduce((n,p) => n + p.pieces.length, 0) > 64) return null;
  const scene = new T.Group();
  const labels = new Map();
  const shapes = new Map();
  parts.forEach(({ id, label, pieces, motion, zoom = 1, pivot = pieces[0].slice(1, 4) }, index) => {
    const group = new T.Group();
    const surface = new T.MeshStandardMaterial({ color: palette[index], metalness: 0.38, roughness: 0.4 });
    group.name = id;
    group.position.fromArray(pivot);
    scene.add(group);
    const anchor = new T.Object3D();
    for (const p of pieces) {
      const [kind, x, y, z, w, h, d, rx, ry, rz] = p;
      if (!shapes.has(kind)) shapes.set(kind, geometry(kind));
      const node = new T.Mesh(shapes.get(kind), surface);
      node.position.set(x, y, z).sub(group.position);
      node.scale.set(w, h, d);
      node.rotation.set(rx * rad, ry * rad, rz * rad);
      group.add(node);
      if (p === pieces[0]) {
        // Use a vertex on the mesh rather than its centre, which may be a hole.
        const vertices = node.geometry.attributes.position;
        const vertex = new T.Vector3();
        let best = -Infinity;
        for (let i = 0; i < vertices.count; i++) {
          vertex.fromBufferAttribute(vertices, i).multiply(node.scale).applyQuaternion(node.quaternion);
          const score = vertex.z + vertex.y * 0.21 + vertex.x * 0.09;
          if (score > best) {
            best = score;
            anchor.position.fromBufferAttribute(vertices, i);
          }
        }
        node.add(anchor);
      }
    }
    labels.set(id, { text: label, anchor, group, surface, motion, axis: axes[motion?.at(-1)], zoom, origin: group.position.clone() });
  });
  const rig = {
    labels, active: '', phase: 0,
    update(name, dt) {
      const joint = labels.get(name);
      if (this.active !== name) {
        const last = labels.get(this.active);
        if (last) {
          last.surface.emissive.setHex(0);
          last.group.position.copy(last.origin);
          last.group.rotation.set(0, 0, 0);
        }
        this.active = name;
        this.phase = 0;
        joint?.surface.emissive.setHex(0xff9518);
      }
      if (!joint?.motion) return;
      const { group, axis, origin, motion } = joint;
      this.phase += dt * 3;
      if (motion.startsWith('spin')) group.rotation[axis] = this.phase;
      else group.position[axis] = origin[axis] + 0.18 * Math.sin(this.phase);
    },
  };
  return { scene, rig, animations: [], asset: { extras: { pose: [-0.26, 0.14] } } };
}
