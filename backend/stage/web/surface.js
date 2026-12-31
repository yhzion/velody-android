// His surroundings as the phone's camera sees them (tools/reality, #480): the grid of depths of one picture, laid out in metres around
// him for reality.js to draw with that picture on it: x to his right, y up from the road, z behind him.

const ROAD_M = 0.25; // nearer to the road than this is the road
const EDGE = 1.3; // a triangle whose far corner is this much farther than its near one would span a gap between two things
const ROADSIDE_M = 5; // of what he has passed only what lies this far to a side is kept: nothing that drives along with him

/** 16-bit centimetres, as they travel. */
function centimetres(text) {
  const bytes = atob(text);
  const depth = new Uint16Array(bytes.length / 2);
  for (let i = 0; i < depth.length; i++) depth[i] = bytes.charCodeAt(2 * i) | (bytes.charCodeAt(2 * i + 1) << 8);
  return depth;
}

/** The triangles of one picture. `down`: the road's normal as the camera sees it, `height`: of the camera over the road, `near`: what is
 * nearer ahead than this is his own car or hand. `sides`: of the same triangles those at the roadside; `road`: the points on the road; `sky`: the points where nothing is in reach. */
export function surfaceMesh({ columns, rows, focal, down, height, depth }, near) {
  const cm = centimetres(depth);
  const long = Math.hypot(...down);
  const [ux, uy, uz] = down.map((v) => -v / long); // up
  let fx = -uz * ux, fy = -uz * uy, fz = 1 - uz * uz; // where the camera looks, along the road
  const ahead = Math.hypot(fx, fy, fz);
  fx /= ahead, fy /= ahead, fz /= ahead;
  const rx = fy * uz - fz * uy, ry = fz * ux - fx * uz, rz = fx * uy - fy * ux; // to his right

  const points = columns * rows;
  const positions = new Float32Array(points * 3);
  const uvs = new Float32Array(points * 2);
  const seen = new Uint8Array(points);
  const onRoad = [], sky = [];
  for (let r = 0, i = 0; r < rows; r++) {
    for (let c = 0; c < columns; c++, i++) {
      uvs[2 * i] = (c + 0.5) / columns;
      uvs[2 * i + 1] = 1 - (r + 0.5) / rows;
      const z = cm[i] / 100;
      if (!z) {
        if (r < rows / 2) sky.push(i);
        continue;
      }
      const x = ((c + 0.5 - columns / 2) / focal) * z, y = ((r + 0.5 - rows / 2) / focal) * z;
      const forward = x * fx + y * fy + z * fz;
      if (forward < near) continue;
      const over = x * ux + y * uy + z * uz + height;
      positions[3 * i] = x * rx + y * ry + z * rz;
      positions[3 * i + 1] = Math.abs(over) < ROAD_M ? 0 : over;
      positions[3 * i + 2] = -forward;
      seen[i] = 1;
      if (!positions[3 * i + 1]) onRoad.push(i);
    }
  }

  const index = [], sides = [];
  const add = (a, b, c) => {
    if (!(seen[a] && seen[b] && seen[c])) return;
    const road = !positions[3 * a + 1] && !positions[3 * b + 1] && !positions[3 * c + 1];
    if (!road && Math.max(cm[a], cm[b], cm[c]) > EDGE * Math.min(cm[a], cm[b], cm[c])) return;
    index.push(a, b, c);
    const x = [positions[3 * a], positions[3 * b], positions[3 * c]];
    if (Math.min(...x) > ROADSIDE_M || Math.max(...x) < -ROADSIDE_M) sides.push(a, b, c);
  };
  for (let r = 0; r + 1 < rows; r++) {
    for (let c = 0; c + 1 < columns; c++) {
      const a = r * columns + c, below = a + columns;
      add(a, below, a + 1);
      add(a + 1, below, below + 1);
    }
  }
  return { positions, uvs, index: Uint32Array.from(index), sides: Uint32Array.from(sides), road: onRoad, sky };
}
