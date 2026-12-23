// Simple drawings that a word can turn into: what it says, in a few strokes. Paths in a square of 100, filled; a second outline
// inside the first is a hole. Anybody who directs a song can bring a path of his own instead of a name.
export const SIGNS = {
  heart: 'M50 90 C10 60 4 40 8 26 C13 8 38 6 50 26 C62 6 87 8 92 26 C96 40 90 60 50 90 Z',
  moon: 'M64 8 C36 10 18 30 18 52 C18 76 38 94 62 92 C72 91 80 87 86 80 C62 82 46 68 46 46 C46 30 52 16 64 8 Z',
  star: 'M50 4 L61 37 L96 38 L68 59 L78 93 L50 73 L22 93 L32 59 L4 38 L39 37 Z',
  sun: 'M50 28 C62 28 72 38 72 50 C72 62 62 72 50 72 C38 72 28 62 28 50 C28 38 38 28 50 28 Z M46 4 L54 4 L53 20 L47 20 Z M46 96 L54 96 L53 80 L47 80 Z M4 46 L4 54 L20 53 L20 47 Z M96 46 L96 54 L80 53 L80 47 Z M15 20 L20 15 L31 27 L27 31 Z M85 20 L80 15 L69 27 L73 31 Z M15 80 L20 85 L31 73 L27 69 Z M85 80 L80 85 L69 73 L73 69 Z',
  drop: 'M50 6 C56 26 80 46 80 66 C80 82 67 94 50 94 C33 94 20 82 20 66 C20 46 44 26 50 6 Z',
  cloud: 'M26 78 C10 78 4 66 8 56 C10 48 18 44 25 45 C26 30 38 22 50 24 C60 25 68 32 70 42 C84 40 96 48 95 61 C94 72 86 78 76 78 Z',
  flame: 'M52 4 C58 24 82 38 80 64 C79 82 66 95 50 95 C32 95 20 82 20 65 C20 52 28 44 34 34 C36 44 40 48 45 48 C50 38 44 20 52 4 Z',
  flower: 'M50 38 C40 26 40 8 50 6 C60 8 60 26 50 38 C62 30 82 24 88 34 C90 44 74 50 58 50 C74 54 86 66 80 76 C70 82 58 68 52 56 C54 72 52 90 42 92 C32 88 38 70 47 56 C34 66 18 70 14 60 C14 50 30 48 43 48 C28 42 16 32 22 22 C32 18 44 28 50 38 Z',
  leaf: 'M88 10 C90 52 70 82 34 82 C28 82 24 80 21 77 L10 92 L5 88 L17 72 C6 40 40 12 88 10 Z',
  bird: 'M4 40 C20 26 38 30 50 48 C62 30 80 26 96 40 C82 38 68 46 58 62 C56 68 54 72 50 76 C46 72 44 68 42 62 C32 46 18 38 4 40 Z',
  eye: 'M3 50 C18 26 34 16 50 16 C66 16 82 26 97 50 C82 74 66 84 50 84 C34 84 18 74 3 50 Z M50 30 C39 30 30 39 30 50 C30 61 39 70 50 70 C61 70 70 61 70 50 C70 39 61 30 50 30 Z',
  house: 'M50 8 L95 48 L84 48 L84 92 L60 92 L60 62 L40 62 L40 92 L16 92 L16 48 L5 48 Z',
  door: 'M22 6 L78 6 L78 94 L22 94 Z M66 46 C70 46 73 49 73 53 C73 57 70 60 66 60 C62 60 59 57 59 53 C59 49 62 46 66 46 Z',
  key: 'M30 26 C43 26 53 35 55 46 L96 46 L96 66 L86 66 L86 57 L78 57 L78 68 L68 68 L68 57 L55 57 C52 67 42 76 30 76 C16 76 5 65 5 51 C5 37 16 26 30 26 Z M29 40 C23 40 18 45 18 51 C18 57 23 62 29 62 C35 62 40 57 40 51 C40 45 35 40 29 40 Z',
  letter: 'M6 20 L94 20 L94 80 L6 80 Z M12 29 L50 56 L88 29 L88 27 L50 47 L12 27 Z',
  umbrella: 'M50 8 C76 8 96 28 96 52 C88 44 76 44 70 52 C64 44 58 43 54 47 L54 80 C54 90 46 96 38 94 C32 92 29 87 30 80 L37 80 C37 84 39 87 42 87 C45 87 46 84 46 80 L46 47 C42 43 36 44 30 52 C24 44 12 44 4 52 C4 28 24 8 50 8 Z',
  bolt: 'M60 3 L18 56 L45 56 L36 97 L82 40 L54 40 Z',
  snow: 'M46 4 L54 4 L54 24 L66 14 L70 20 L54 34 L54 43 L62 38 L66 18 L73 20 L70 35 L86 25 L90 32 L74 42 L88 47 L86 54 L66 48 L57 50 L66 53 L86 46 L88 53 L74 58 L90 68 L86 75 L70 65 L73 80 L66 82 L62 62 L54 57 L54 66 L70 80 L66 86 L54 76 L54 96 L46 96 L46 76 L34 86 L30 80 L46 66 L46 57 L38 62 L34 82 L27 80 L30 65 L14 75 L10 68 L26 58 L12 53 L14 46 L34 53 L43 50 L34 48 L14 54 L12 47 L26 42 L10 32 L14 25 L30 35 L27 20 L34 18 L38 38 L46 43 L46 34 L30 20 L34 14 L46 24 Z',
  wave: 'M2 62 C14 30 42 14 66 26 C82 34 84 52 70 56 C62 58 56 50 60 44 C44 42 40 62 54 70 C68 78 84 74 98 64 L98 90 L2 90 Z',
  boat: 'M48 6 L48 62 L10 62 Z M54 18 L88 62 L54 62 Z M4 68 L96 68 C92 84 82 92 70 92 L30 92 C18 92 8 84 4 68 Z',
  ring: 'M50 24 C72 24 88 40 88 60 C88 80 72 96 50 96 C28 96 12 80 12 60 C12 40 28 24 50 24 Z M50 36 C35 36 24 46 24 60 C24 74 35 84 50 84 C65 84 76 74 76 60 C76 46 65 36 50 36 Z M38 4 L62 4 L70 14 L50 30 L30 14 Z',
  cup: 'M12 20 L74 20 L74 32 C88 30 96 38 95 50 C94 62 84 68 71 66 C66 78 56 84 43 84 C24 84 12 72 12 52 Z M74 41 L73 57 C81 58 86 54 86 48 C86 43 81 40 74 41 Z',
  crown: 'M6 26 L28 48 L50 12 L72 48 L94 26 L86 84 L14 84 Z',
  cat: 'M12 8 L36 24 C45 21 55 21 64 24 L88 8 L88 56 C88 78 70 92 50 92 C30 92 12 78 12 56 Z M32 46 C27 46 26 58 32 60 C38 58 37 46 32 46 Z M68 46 C63 46 62 58 68 60 C74 58 73 46 68 46 Z',
  hand: 'M34 96 C22 84 10 66 6 54 C8 48 15 49 19 54 L27 63 L24 22 C24 15 33 14 34 21 L39 46 L41 10 C42 3 51 3 51 10 L52 45 L59 14 C61 7 69 9 68 16 L64 48 L75 28 C79 22 86 26 84 33 C78 52 78 80 66 96 Z',
  smile: 'M50 4 C76 4 96 24 96 50 C96 76 76 96 50 96 C24 96 4 76 4 50 C4 24 24 4 50 4 Z M33 32 C28 32 27 46 33 47 C39 46 38 32 33 32 Z M67 32 C62 32 61 46 67 47 C73 46 72 32 67 32 Z M24 58 C30 86 70 86 76 58 C62 68 38 68 24 58 Z',
  note: 'M38 8 L88 4 L88 70 C88 82 78 88 68 86 C58 84 55 74 62 67 C67 62 74 61 78 63 L78 26 L48 29 L48 80 C48 92 38 98 28 96 C18 94 15 84 22 77 C27 72 34 71 38 73 Z',
  balloon: 'M50 4 C74 4 90 22 90 44 C90 64 72 80 54 83 L58 91 L52 91 L52 98 L48 98 L48 91 L42 91 L46 83 C28 80 10 64 10 44 C10 22 26 4 50 4 Z',
  bell: 'M46 6 L54 6 L54 14 C74 17 82 32 82 50 C82 64 86 70 94 78 L6 78 C14 70 18 64 18 50 C18 32 26 17 46 14 Z M38 83 L62 83 C61 91 56 95 50 95 C44 95 39 91 38 83 Z',
  phone: 'M28 4 L72 4 C77 4 80 7 80 12 L80 88 C80 93 77 96 72 96 L28 96 C23 96 20 93 20 88 L20 12 C20 7 23 4 28 4 Z M28 14 L28 80 L72 80 L72 14 Z',
  car: 'M4 52 L18 48 L32 28 L66 28 L82 48 C92 49 96 54 96 62 L96 74 L88 74 C87 82 82 86 76 86 C70 86 65 82 64 74 L36 74 C35 82 30 86 24 86 C18 86 13 82 12 74 L4 74 Z M38 35 L30 48 L48 48 L48 35 Z M55 35 L55 48 L72 48 L62 35 Z',
  butterfly: 'M50 40 C40 12 10 4 6 20 C4 38 18 52 38 52 C22 56 14 72 22 84 C34 94 46 78 50 60 C54 78 66 94 78 84 C86 72 78 56 62 52 C82 52 96 38 94 20 C90 4 60 12 50 40 Z',
};

/** Points along an SVG path of absolute or relative M L H V C S Q T Z; null when it is anything else or too long. */
export function points(d, fine = 8) {
  if (typeof d !== 'string' || d.length > 1600 || /[^mlhvcsqtzMLHVCSQTZ\d\s.,+-]/.test(d)) return null;
  const out = [];
  let [x, y, sx, sy, lx, ly] = [0, 0, 0, 0, 0, 0];
  let was = '';
  for (const [, op, rest] of d.matchAll(/([a-z])([^a-z]*)/gi)) {
    const n = (rest.match(/[+-]?(?:\d+\.?\d*|\.\d+)/g) ?? []).map(Number);
    const up = op.toUpperCase();
    const size = { M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, Z: 0 }[up];
    if (up === 'Z') {
      [x, y] = [sx, sy];
      was = up;
      continue;
    }
    for (let i = 0; i + size <= n.length; i += size) {
      const a = n.slice(i, i + size).map((v, k) => (op === up ? v : v + (up === 'V' ? y : up === 'H' ? x : k % 2 ? y : x)));
      const curve = (p) => {
        for (let k = 1; k <= fine; k++) {
          let q = [[x, y], ...p];
          while (q.length > 1) q = q.slice(1).map((b, j) => [q[j][0] + ((b[0] - q[j][0]) * k) / fine, q[j][1] + ((b[1] - q[j][1]) * k) / fine]);
          out.at(-1).push(q[0]);
        }
        [lx, ly] = p.at(-2);
      };
      if (up === 'M' && i === 0) out.push([[a[0], a[1]]]), ([sx, sy] = a);
      else if (!out.length) return null;
      else if (up === 'M' || up === 'L') out.at(-1).push([a[0], a[1]]);
      else if (up === 'H') out.at(-1).push([a[0], y]);
      else if (up === 'V') out.at(-1).push([x, a[0]]);
      else if (up === 'C') curve([[a[0], a[1]], [a[2], a[3]], [a[4], a[5]]]);
      else if (up === 'S') curve([/[CS]/.test(was) ? [2 * x - lx, 2 * y - ly] : [x, y], [a[0], a[1]], [a[2], a[3]]]);
      else if (up === 'Q') curve([[a[0], a[1]], [a[2], a[3]]]);
      else if (up === 'T') curve([/[QT]/.test(was) ? [2 * x - lx, 2 * y - ly] : [x, y], [a[0], a[1]]]);
      [x, y] = out.at(-1).at(-1);
      was = up;
    }
  }
  return out.length && out.length < 24 && out.flat().every((p) => Number.isFinite(p[0]) && Number.isFinite(p[1])) ? out : null;
}

const area = (c) => c.reduce((s, p, i) => s + p[0] * c[(i + 1) % c.length][1] - c[(i + 1) % c.length][0] * p[1], 0) / 2;
const inside = ([x, y], c) => c.reduce((odd, a, i) => {
  const b = c[(i + 1) % c.length];
  return (a[1] > y) !== (b[1] > y) && x < ((b[0] - a[0]) * (y - a[1])) / (b[1] - a[1]) + a[0] ? !odd : odd;
}, false);

/** A drawing in the form of a letter, 860 thousandths of an em high. */
export function trace(d) {
  const all = points(d)?.filter((c) => c.length > 2 && Math.abs(area(c)) > 4);
  if (!all?.length) return null;
  const outer = [];
  const holes = [];
  for (const c of all) (all.some((o) => o !== c && Math.abs(area(o)) > Math.abs(area(c)) && inside(c[0], o)) ? holes : outer).push(c);
  const flat = (c, back) => (area(c) > 0 === back ? [...c].reverse() : c).flatMap(([x, y]) => [Math.round(x * 8.6), Math.round(y * 8.6 - 800)]);
  const c = outer.map((o) => [flat(o, false), ...holes.filter((h) => inside(h[0], o)).map((h) => flat(h, true))]);
  const h = outer.sort((a, b) => Math.abs(area(b)) - Math.abs(area(a))).slice(0, 3).map((o) => hull(o).flatMap(([x, y]) => [x * 8.6, y * 8.6 - 800]));
  return { w: 860, p: [{ c, h }] };
}

function hull(c) {
  const p = [...c].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const half = (list) => {
    const s = [];
    for (const q of list) {
      while (s.length > 1 && (s.at(-1)[0] - s.at(-2)[0]) * (q[1] - s.at(-2)[1]) - (s.at(-1)[1] - s.at(-2)[1]) * (q[0] - s.at(-2)[0]) <= 0) s.pop();
      s.push(q);
    }
    return s.slice(0, -1);
  };
  const all = [...half(p), ...half(p.reverse())];
  while (all.length > 8) {
    let [least, at] = [Infinity, 0];
    all.forEach((q, i) => {
      const s = Math.abs(area([all.at(i - 1), q, all[(i + 1) % all.length]]));
      if (s < least) [least, at] = [s, i];
    });
    all.splice(at, 1);
  }
  return all;
}
