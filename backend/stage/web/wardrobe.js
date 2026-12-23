// What she can put on, hold and do up: hair, hats, glasses, jewels, clothes, shoes and props. All of it is drawn with one short
// notation, so that a piece somebody invents for a song is made of the same strokes and checked by the same reader:
//   strokes are separated by |, each is `brush shape`; a leading = draws it on the other side of the middle, too
//   brushes: a b c the colours of the piece, shaded and with an edge; A B C flat; w white, k ink, W K flat; l+colour a line (la, lb, lk, lw),
//            h+colour a light line; a number behind it is the width (la3)
//   shapes: an SVG path of numbers, `o x y rx [ry]` an ellipse, `t x y size [WORDS]` lettering, `t/30 x y size` turned by 30 degrees (the piece's own text when it has one)
// Units are those of the cue language: her drop has the radius 60 around 0 0, y goes down. Props are drawn around the point where they are held.

const rgb = (hex) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
const hex = (c) => `#${c.map((v) => Math.round(Math.min(1, Math.max(0, v)) * 255).toString(16).padStart(2, '0')).join('')}`;
const mix = (a, b, k) => a.map((v, i) => v + (b[i] - v) * k);
const light = (c) => 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
const lit = (c, k) => hex(mix(rgb(c), [1, 1, 1], k));
const deep = (c, k) => { // darker, but never grey: the colour gets purer
  const v = rgb(c), g = light(v);
  return hex(v.map((x) => Math.max(0, g + (x - g) * 1.15) * (1 - k)));
};
const edge = (c) => (light(rgb(c)) < 0.16 ? lit(c, 0.3) : deep(c, 0.52)); // a dark thing has a light edge
const COLOR = /^#[0-9a-f]{6}$/i;
const PATH = /^[MmLlHhVvCcSsQqTtAaZz\d\s.,-]+$/;
const BRUSH = /^(=?)([lh]?)([abcwkABCWK])(\d*\.?\d+)?\s+([\s\S]+)$/;
const plain = (s) => s.replace(/[<>&"']/g, '');

const PATTERNS = {
  dots: (c) => `<pattern id="P" width="12" height="12" patternUnits="userSpaceOnUse"><circle cx="3" cy="3" r="2.1" fill="${c}"/><circle cx="9" cy="9" r="2.1" fill="${c}"/></pattern>`,
  stripes: (c) => `<pattern id="P" width="9" height="9" patternUnits="userSpaceOnUse"><path d="M0 0H9V4H0Z" fill="${c}"/></pattern>`,
  check: (c) => `<pattern id="P" width="14" height="14" patternUnits="userSpaceOnUse"><path d="M0 0H7V14H0Z M0 0H14V7H0Z" fill="${c}" fill-opacity=".5"/></pattern>`,
  hearts: (c) => `<pattern id="P" width="16" height="15" patternUnits="userSpaceOnUse"><path d="M4 7C-2 3 1-1 4 2C7-1 10 3 4 7Z M12 14C6 10 9 6 12 9C15 6 18 10 12 14Z" fill="${c}"/></pattern>`,
  stars: (c) => `<pattern id="P" width="18" height="18" patternUnits="userSpaceOnUse"><path d="M5 1L6 4H9L7 6L8 9L5 7L2 9L3 6L1 4H4Z M14 10L15 13H18L16 15L17 18L14 16L11 18L12 15L10 13H13Z" fill="${c}"/></pattern>`,
  camo: (c) => `<pattern id="P" width="30" height="26" patternUnits="userSpaceOnUse"><path d="M2 4Q9 0 13 6Q9 12 4 10ZM18 14Q26 10 28 18Q20 24 16 20ZM20 2Q26 2 25 7Q19 8 20 2ZM4 18Q10 16 10 22Q4 25 4 18Z" fill="${c}"/></pattern>`,
};

/** The notation as SVG; null when it is not one. */
export function drawn(art, box, colors, { text = '', pattern = '' } = {}) {
  const c = { a: colors[0], b: colors[1] ?? colors[0], c: colors[2] ?? colors[1] ?? colors[0], w: '#ffffff', k: '#17131f' };
  const out = [];
  for (const piece of art.split('|')) {
    const m = BRUSH.exec(piece.trim());
    if (!m) return null;
    const [, twice, kind, name, width, shape] = m;
    const key = name.toLowerCase();
    const flat = name !== key;
    const color = c[key];
    const paint = kind ? `fill="none" stroke="${kind === 'h' ? lit(color, 0.62) : flat || key === 'w' || key === 'k' ? color : edge(color)}" stroke-width="${width ?? 1.8}" stroke-linecap="round" stroke-linejoin="round"`
      : flat ? `fill="${color}"` : `fill="url(#${key})" stroke="${edge(color)}" stroke-width="${width ?? 1.9}" stroke-linejoin="round"`;
    const [first, ...n] = shape.trim().split(/\s+/);
    let el;
    if (first === 'o') {
      const [x, y, rx, ry = rx] = n.map(Number);
      if (![x, y, rx, ry].every(Number.isFinite)) return null;
      el = `<ellipse cx="${x}" cy="${y}" rx="${rx}" ry="${ry}" ${paint}/>`;
    } else if (/^t(\/-?\d+)?$/.test(first)) {
      const [x, y, size] = n.map(Number);
      const words = plain(text || n.slice(3).join(' ')).slice(0, 12);
      if (![x, y, size].every(Number.isFinite)) return null;
      const fits = Math.min(size, (size * 3.4) / Math.max(1, [...words].length * 0.62));
      el = words && `<text x="${x}" y="${y}" font-size="${fits}" text-anchor="middle" dominant-baseline="central" font-family="'Arial Black','Roboto','Noto Sans KR',sans-serif" font-weight="900"${first === 't' ? '' : ` transform="rotate(${first.slice(2)} ${x} ${y})"`} ${paint}>${words}</text>`;
    } else if (PATH.test(shape) && /^[Mm]/.test(shape.trim())) {
      el = `<path d="${shape}" ${paint}/>`;
      if (pattern in PATTERNS && key === 'a' && !kind && !flat) el += `<path d="${shape}" fill="url(#P)"/>`;
    } else return null;
    out.push(el);
    if (twice) out.push(`<g transform="scale(-1 1)">${el}</g>`);
  }
  const shade = ['a', 'b', 'c', 'w', 'k'].map((k) => `<linearGradient id="${k}" x1=".3" y1="0" x2=".62" y2="1"><stop offset="0" stop-color="${lit(c[k], 0.26)}"/><stop offset=".5" stop-color="${c[k]}"/><stop offset="1" stop-color="${k === 'w' ? '#d9deee' : deep(c[k], 0.24)}"/></linearGradient>`).join('');
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box[0]} ${box[1]} ${box[2] - box[0]} ${box[3] - box[1]}"><defs>${shade}${PATTERNS[pattern]?.(lit(c.b, 0)) ?? ''}</defs>${out.join('')}</svg>`;
}

// ------------------------------------------------------------------ the pieces

// `at`: where it sits: drop (drawn around her middle), eyes, mouth, ear, side, over, front, top. `slot`: only one of a slot is on at a time.
// `play`: what she does with it when she plays with it. `behind`: it lies behind her. The first variant is the usual one.
/** Things in a row along the line of a necklace: `one(x, y, i)` draws each. */
const along = (n, one, deep_ = 34) => Array.from({ length: n }, (_, i) => { const q = (i / (n - 1)) * 2 - 1; return one((q * 54).toFixed(1), (24 + deep_ * (1 - q * q)).toFixed(1), i); }).join('|');
const NECKLACES = {
  chain: `${along(17, (x, y, i) => (i % 2 ? `a o ${x} ${y} 5.4 4.2` : `la3 o ${x} ${y} 4.6 3.6`))}|a M-15 58H15V74H-15Z|lb0.1 M0 0|B t 0 66 13 $`,
  heart: `la2 M-54 24Q0 92 54 24|b M0 78C-18 64 -12 50 0 58C12 50 18 64 0 78Z|hw2.6 M-7 60Q-6 57 -3 57`,
  pearls: along(15, (x, y) => `w o ${x} ${y} 5`),
  cross: `la2.6 M-54 24Q0 92 54 24|a M-3.4 56H3.4V62H9V68H3.4V84H-3.4V68H-9V62H-3.4Z`,
};
export const PIECES = {
  // ---- hair: the front of it; tails, braids and long hair hang as strands (HAIR below)
  fringe: { slot: 'fringe', at: 'drop', box: [-74, -90, 74, 24], c: ['#4a2c23'], z: 0.62, art: {
    full: `a M-62 14C-72 -44 -40 -74 0 -74C40 -74 72 -44 62 14C57 4 55 -14 51 -32Q45 -26 38 -34Q30 -25 21 -34Q11 -25 1 -34Q-10 -25 -19 -34Q-29 -25 -37 -34Q-45 -26 -51 -32C-55 -14 -57 4 -62 14Z|la1.3 M2 -71Q-14 -58 -19 -36|la1.3 M4 -71Q4 -56 1 -36|la1.3 M8 -70Q24 -58 21 -36|=la1.3 M12 -70Q44 -58 51 -34|ha4 M-44 -47Q-30 -57 -13 -59|ha4 M10 -59Q28 -57 40 -49`,
    side: `a M-62 14C-72 -44 -40 -74 0 -74C40 -74 72 -44 62 14C58 -2 57 -14 49 -21C28 -27 -4 -35 -24 -58C-28 -42 -40 -28 -51 -22C-57 -10 -58 4 -62 14Z|la1.3 M-22 -66C-4 -46 26 -34 50 -26|la1.3 M-16 -70C8 -52 34 -44 56 -28|la1.3 M-26 -62Q-34 -42 -50 -28|ha4 M-6 -58Q18 -46 38 -42|ha3.5 M-50 -42Q-46 -50 -38 -56`,
    curtain: `a M-63 22C-74 -42 -40 -74 0 -74C40 -74 74 -42 63 22C58 -8 46 -34 4 -60L0 -64L-4 -60C-46 -34 -58 -8 -63 22Z|=la1.3 M4 -68C32 -58 54 -34 60 0|=la1.3 M3 -66C24 -54 46 -34 56 -10|=ha4 M22 -60Q40 -50 50 -34`,
    slick: `a M-60 -6C-68 -48 -38 -74 0 -74C38 -74 68 -48 60 -6C52 -36 28 -52 0 -52C-28 -52 -52 -36 -60 -6Z|la1.2 M-54 -24Q-30 -58 12 -72|la1.2 M-30 -47Q-12 -62 14 -72|la1.2 M54 -24Q42 -54 16 -72|la1.2 M26 -48Q24 -60 16 -72|ha4 M-44 -48Q-28 -61 -10 -65`,
    messy: `a M-62 10C-72 -38 -52 -62 -44 -64L-46 -76L-28 -72L-20 -84L-4 -75L12 -86L20 -74L40 -78L40 -66C56 -58 72 -38 62 10L52 -28L42 -20L36 -36L24 -22L14 -38L0 -22L-10 -38L-24 -21L-34 -37L-44 -20L-52 -30Z|la1.3 M-20 -74Q-26 -56 -24 -30|la1.3 M8 -76Q4 -56 0 -32|la1.3 M30 -70Q32 -52 24 -32|ha4 M-46 -46Q-34 -58 -18 -61|ha3.5 M14 -60Q28 -58 38 -50`,
  } },
  bob: { slot: 'back', at: 'drop', behind: true, box: [-88, -78, 88, 62], c: ['#4a2c23'], art: 'a M-60 -40C-86 -10 -88 34 -72 50C-60 58 -44 52 -38 40L38 40C44 52 60 58 72 50C88 34 86 -10 60 -40C40 -80 -40 -80 -60 -40Z|=la1.4 M66 -20Q78 14 66 48|=ha4 M74 -6Q79 12 75 28' },
  bun: { slot: 'bun', at: 'drop', box: [-62, -116, 62, -44], c: ['#4a2c23', '#ff6fa5'], z: 0.2, play: 'pop', art: {
    top: 'a o 0 -86 25 23|la1.5 M-18 -90Q-4 -108 14 -94Q22 -82 8 -76Q-6 -74 -6 -84Q-2 -92 8 -88|ha4 M-14 -98Q-8 -104 0 -105|b M-18 -68Q0 -60 18 -68Q20 -62 16 -59Q0 -54 -16 -59Q-20 -62 -18 -68Z',
    space: '=a o 40 -72 19 18|=la1.5 M28 -76Q38 -90 50 -78Q54 -68 44 -66Q36 -68 40 -75|=ha3.5 M31 -82Q36 -87 42 -87|=b M24 -60Q34 -52 48 -56Q46 -50 38 -50Q26 -52 24 -60Z',
  } },
  scrunchie: { slot: 'tie', at: 'tie', box: [-15, -12, 15, 12], c: ['#ff5f8f'], z: 0.7, art: { scrunchie: 'a M-12 -5Q-8 -11 -3 -7Q1 -12 6 -8Q13 -8 12 -1Q14 6 7 7Q2 12 -3 8Q-9 10 -11 4Q-15 0 -12 -5Z|la1.2 M-6 -4Q-4 0 -6 4|la1.2 M1 -5Q2 0 0 5|la1.2 M7 -3Q8 1 6 4', bow: '=a M2 0C10 -14 16 -11 14 0C16 11 10 14 2 0Z|a o 0 0 3.6 4.2|=la1.2 M4 0L10 -2' } },
  // ---- on the head
  cap: { slot: 'head', at: 'drop', box: [-88, -108, 88, -8], c: ['#1c1d26', '#e8323c', '#ffffff'], z: 0.75, play: 'tip', art: {
    front: 'a M-55 -38C-58 -88 -32 -101 0 -101C32 -101 58 -88 55 -38Q0 -52 -55 -38Z|la1.4 M0 -101V-46|=la1.4 M6 -101Q34 -84 34 -45|b M-70 -36C-46 -52 46 -52 70 -36C75 -29 72 -23 64 -23C34 -35 -34 -35 -64 -23C-72 -23 -75 -29 -70 -36Z|hb2 M-52 -37Q0 -49 52 -37|b o 0 -102 5 3|c M-25 -80Q0 -87 25 -80V-56Q0 -62 -25 -56Z|K t 0 -69 17',
    side: 'a M-52 -30C-62 -78 -40 -100 -6 -102C28 -104 56 -88 58 -46Q8 -48 -52 -30Z|la1.4 M-4 -102Q-22 -72 -20 -39|la1.4 M0 -102Q26 -80 26 -46|b M-54 -28C-30 -44 -8 -48 -2 -47C-8 -30 -40 -14 -76 -14C-88 -15 -84 -26 -54 -28Z|hb2 M-70 -19Q-36 -24 -14 -40|b o -4 -103 5 3|c M-6 -80Q18 -86 38 -76L38 -54Q16 -60 -6 -56Z|K t 16 -69 15',
    back: 'b M-34 -88Q-66 -92 -70 -76Q-50 -80 -36 -72Z|a M-56 -36C-58 -88 -32 -101 0 -101C32 -101 58 -88 56 -36Q30 -47 24 -48C22 -70 -22 -70 -24 -48Q-30 -47 -56 -36Z|la1.4 M0 -101V-66|=la1.4 M6 -101Q36 -84 38 -44|b M-27 -53Q0 -60 27 -53V-45Q0 -52 -27 -45Z|=K o 12 -51 1.8',
  } },
  beanie: { slot: 'head', at: 'drop', box: [-68, -118, 68, -20], c: ['#ff8a5b', '#ffe2c4'], z: 0.75, play: 'pop', art: { pompom: 'a M-58 -36C-60 -90 -30 -100 0 -100C30 -100 60 -90 58 -36Z|=la1.6 M10 -99Q30 -80 30 -44|la1.6 M0 -100V-44|b M-62 -46Q0 -60 62 -46Q66 -34 61 -27Q0 -42 -61 -27Q-66 -34 -62 -46Z|=lb1.3 M12 -52V-38|=lb1.3 M26 -50V-36|=lb1.3 M40 -47V-33|lb1.3 M0 -53V-39|w o 0 -104 13 12|lw1.4 M-6 -108L-2 -103|lw1.4 M6 -109L4 -102', long: 'a M-58 -36C-62 -84 -36 -96 4 -99C34 -118 58 -96 40 -84C54 -76 60 -60 58 -36Z|la1.6 M-20 -94Q-26 -70 -24 -46|la1.6 M8 -98Q6 -70 6 -48|la1.6 M34 -88Q34 -68 32 -46|a M-62 -46Q0 -60 62 -46Q66 -34 61 -27Q0 -42 -61 -27Q-66 -34 -62 -46Z' } },
  bucket: { slot: 'head', at: 'drop', box: [-82, -100, 82, -10], c: ['#7ec8a9', '#ffffff'], z: 0.78, play: 'tip', art: 'a M-44 -48L-36 -90Q0 -100 36 -90L44 -48Z|la1.4 M-44 -52Q0 -64 44 -52|a M-46 -50Q0 -62 46 -50L74 -20Q78 -14 68 -14Q0 -36 -68 -14Q-78 -14 -74 -20Z|lb1.3 M-60 -30Q0 -50 60 -30|lb1.3 M-66 -22Q0 -43 66 -22' },
  beret: { slot: 'head', at: 'drop', box: [-78, -108, 74, -28], c: ['#d6324a'], z: 0.75, play: 'tip', art: 'a M-56 -42C-86 -62 -60 -98 -8 -98C44 -98 78 -78 60 -46Q50 -36 40 -42Q-6 -58 -56 -42Z|la1.4 M-50 -46Q0 -62 50 -46|la3 M-4 -98Q-6 -104 -2 -107|ha4 M-48 -76Q-34 -88 -14 -90' },
  crown: { slot: 'head', at: 'drop', box: [-52, -114, 52, -36], c: ['#ffcf3f', '#ff3d6e', '#5fc8ff'], z: 0.8, play: 'bounce', art: { gold: 'a M-42 -44L-48 -92L-24 -72L0 -106L24 -72L48 -92L42 -44Q0 -58 -42 -44Z|a M-43 -50Q0 -64 43 -50L42 -40Q0 -54 -42 -40Z|=a o 48 -94 4.6|a o 0 -108 5|b o 0 -70 6 7|=c o 24 -62 4.4|=b o 34 -48 2.6|c o 0 -54 3|ha3 M-38 -78L-34 -60', tiara: 'a M-46 -44Q-30 -58 -22 -62Q-14 -78 0 -90Q14 -78 22 -62Q30 -58 46 -44Q0 -62 -46 -44Z|w M0 -84L6 -74L0 -64L-6 -74Z|=w o 22 -56 3.4|=b o 34 -50 2.6' } },
  tophat: { slot: 'head', at: 'drop', box: [-64, -132, 64, -28], c: ['#1b1a24', '#c9304a'], z: 0.78, play: 'tip', art: 'a M-36 -50L-40 -122Q0 -134 40 -122L36 -50Z|a M-60 -44Q0 -64 60 -44Q62 -34 52 -35Q0 -50 -52 -35Q-62 -34 -60 -44Z|b M-37 -64Q0 -74 37 -64L36 -52Q0 -62 -36 -52Z|ha3.5 M-30 -112L-28 -76' },
  cowboy: { slot: 'head', at: 'drop', box: [-88, -110, 88, -22], c: ['#a8652f', '#5a2f16'], z: 0.78, play: 'tip', art: 'a M-38 -50C-42 -92 -28 -106 -14 -100Q0 -92 14 -100C28 -106 42 -92 38 -50Z|a M-84 -58C-70 -30 -40 -44 0 -48C40 -44 70 -30 84 -58C86 -36 56 -24 0 -30C-56 -24 -86 -36 -84 -58Z|b M-39 -60Q0 -70 39 -60L38 -50Q0 -58 -38 -50Z|la1.4 M0 -92V-72' },
  party: { slot: 'head', at: 'drop', box: [-34, -128, 34, -44], c: ['#ff5f8f', '#ffe14d', '#5fc8ff'], z: 0.7, play: 'bounce', art: 'a M-26 -52L0 -118L26 -52Q0 -62 -26 -52Z|lB3 M-14 -82L10 -92|lB3 M-22 -62L18 -78|b o 0 -118 8|C o -6 -70 2.6|C o 9 -64 2.6' },
  santa: { slot: 'head', at: 'drop', box: [-66, -116, 92, -24], c: ['#e02b3c', '#ffffff'], z: 0.78, play: 'pop', art: 'a M-54 -44C-48 -92 -8 -112 34 -98C64 -92 76 -72 74 -58Q58 -76 40 -74Q54 -60 54 -44Z|la1.4 M40 -74Q24 -82 12 -80|w M-60 -50Q0 -66 60 -50Q66 -40 58 -32Q0 -46 -58 -32Q-66 -40 -60 -50Z|w o 75 -50 11' },
  ribbon: { slot: 'pin', at: 'drop', box: [6, -98, 70, -36], c: ['#ff4f7d'], z: 0.8, play: 'pop', art: 'a M38 -68C22 -96 6 -90 10 -68C8 -48 24 -46 38 -66Z|a M40 -68C56 -96 72 -88 68 -68C70 -48 54 -46 40 -66Z|a M34 -62L24 -42L34 -46L40 -38L42 -62Z|a o 39 -67 6 7|la1.3 M32 -68L20 -74|la1.3 M46 -68L58 -74' },
  flowerpin: { slot: 'pin', at: 'drop', box: [14, -86, 66, -34], c: ['#ffffff', '#ffc93d'], z: 0.8, play: 'spin', art: 'a o 40 -76 8.5|a o 55 -65 8.5|a o 49 -48 8.5|a o 31 -48 8.5|a o 25 -65 8.5|b o 40 -60 8' },
  starpin: { slot: 'pin', at: 'drop', box: [12, -88, 68, -32], c: ['#ffd93b'], z: 0.8, play: 'spin', art: 'a M40 -84L47 -68L64 -66L51 -55L55 -38L40 -47L25 -38L29 -55L16 -66L33 -68Z|ha3 M36 -72L32 -66' },
  flowercrown: { slot: 'head', at: 'drop', box: [-66, -86, 66, -22], c: ['#ff9ec7', '#ffe07a', '#8ed6a0'], z: 0.8, play: 'pop', art: '=lc5 M0 -62Q40 -60 58 -30|=c M20 -62Q30 -78 34 -62Z|=c M46 -52Q62 -60 56 -44Z|a o 0 -64 13|b o 0 -64 5|=a o 28 -58 11|=b o 28 -58 4.2|=a o 50 -40 10|=b o 50 -40 4' },
  halo: { slot: 'halo', at: 'drop', box: [-46, -106, 46, -72], c: ['#ffe681'], z: 0.3, play: 'bounce', art: 'la9 M-36 -88C-36 -102 36 -102 36 -88C36 -76 -36 -76 -36 -88Z|lA6 M-36 -88C-36 -102 36 -102 36 -88C36 -76 -36 -76 -36 -88Z|lw2 M-30 -92Q-14 -99 6 -98' },
  horns: { slot: 'halo', at: 'drop', box: [-58, -104, 58, -40], c: ['#e8234a'], z: 0.5, play: 'pop', art: '=a M24 -54C26 -74 40 -84 50 -100C58 -80 52 -58 40 -46Z|=ha2.5 M36 -64Q42 -76 48 -84' },
  catears: { slot: 'halo', at: 'drop', box: [-66, -106, 66, -34], c: ['#2a2430', '#ff9ec7'], z: 0.6, play: 'shake', art: '=a M20 -58L48 -100Q60 -76 58 -36Z|=B M33 -60L47 -86Q53 -70 52 -50Z' },
  bunnyears: { slot: 'halo', at: 'drop', box: [-56, -148, 56, -44], c: ['#ffffff', '#ffb3cf'], z: 0.6, play: 'shake', art: '=a M10 -56C2 -100 12 -144 28 -142C46 -138 42 -92 34 -52Z|=B M18 -66C14 -100 20 -130 28 -130C36 -126 32 -92 28 -64Z' },
  antenna: { slot: 'halo', at: 'drop', box: [-44, -124, 44, -52], c: ['#c9d2e6', '#ff3d5a'], z: 0.5, play: 'shake', art: 'la3.5 M-8 -58L-30 -108|la3.5 M8 -58L30 -108|b o -30 -110 6|b o 30 -110 6|a M-20 -58Q0 -76 20 -58Z' },
  veil: { slot: 'halo', at: 'drop', box: [-92, -88, 92, 86], c: ['#ffffff'], behind: true, art: 'a M0 -84C-70 -84 -90 0 -86 78Q-60 84 -44 74Q0 86 44 74Q60 84 86 78C90 0 70 -84 0 -84Z|=la1 M40 -60Q66 0 60 72' },
  // ---- before the eyes
  glasses: { slot: 'eyes', at: 'eyes', box: [-62, -24, 62, 24], c: ['#2b2536'], z: 0.95, play: 'peek', art: {
    round: '=lA3.4 M2 0A16 16 0 1 0 34 0A16 16 0 1 0 2 0|lA3 M-3 -3Q0 -7 3 -3|=lA3 M33 -4L45 -7|=lw2.2 M9 -5Q12 -10 17 -11',
    square: '=lA3.6 M4 -11Q20 -15 35 -11Q36 6 31 12Q18 16 7 12Q3 2 4 -11Z|lA3 M-4 -5Q0 -8 4 -5|=lA3 M35 -8L46 -9|=lw2.2 M10 -7L15 -8',
    cat: '=lA3.6 M4 -7Q20 -13 40 -18Q38 4 28 11Q14 14 7 7Q3 0 4 -7Z|lA3 M-4 -4Q0 -7 4 -4|=lA3 M39 -15L46 -16|=lw2.2 M11 -5L17 -7',
  } },
  sunglasses: { slot: 'eyes', at: 'eyes', box: [-62, -26, 62, 26], c: ['#15131c', '#3b2f52'], z: 0.95, play: 'peek', art: {
    classic: '=b3.4 M3 -13Q20 -17 38 -13Q39 6 32 13Q18 18 8 12Q2 2 3 -13Z|lA4 M-4 -8Q0 -11 4 -8|=lA3.4 M37 -11L47 -12|lw3 M-30 -8L-22 4|lw3 M-24 -9L-19 -2|lw3 M10 -8L18 4|lw3 M16 -9L21 -2',
    aviator: '=b2 M3 -10Q18 -15 36 -11Q40 4 28 14Q12 20 5 4Z|=lA2.4 M3 -10Q18 -15 36 -11Q40 4 28 14Q12 20 5 4Z|lA2.4 M-4 -9H4|lA2.4 M-6 -13H6|=lA2.4 M36 -9L47 -11|=lw3 M12 -7Q16 0 14 6',
    heart: '=b2.6 M20 16C-2 2 2 -16 12 -14Q18 -13 20 -7Q22 -13 28 -14C38 -16 42 2 20 16Z|lA3 M-3 -6Q0 -9 3 -6|=lA3 M36 -7L46 -9|=lw2.8 M10 -8Q8 -4 11 1',
    star: '=b2.6 M20 -21L25 -8L39 -7L28 2L32 16L20 8L8 16L12 2L1 -7L15 -8Z|lA3 M-3 -5H3|=lA3 M38 -7L47 -9|=lw2.6 M17 -10L14 -3',
    shield: 'b2.6 M-42 -13Q0 -19 42 -13Q44 4 32 10Q14 14 6 6Q0 2 -6 6Q-14 14 -32 10Q-44 4 -42 -13Z|=lA3.4 M41 -11L47 -12|lw3.4 M-32 -8L-14 -10|lw2.4 M12 -11L18 -11',
  } },
  mask: { slot: 'eyes', at: 'eyes', box: [-56, -34, 56, 24], c: ['#7a2bd6', '#ffd257'], z: 0.95, play: 'peek', art: 'a M0 -6C-16 -22 -40 -22 -52 -30C-50 -4 -40 18 -22 16Q-8 14 0 6Q8 14 22 16C40 18 50 -4 52 -30C40 -22 16 -22 0 -6Z|=K M8 -1Q18 -11 32 -5Q28 9 18 8Q10 7 8 -1Z|=lb2 M8 -10Q28 -20 46 -20|b o 0 -8 4' },
  eyepatch: { slot: 'eyes', at: 'eyes', box: [-62, -40, 62, 18], c: ['#1d1a26'], z: 0.95, play: 'peek', art: 'lA3 M-47 -25Q0 -22 48 3|a M4 -14Q20 -18 34 -8Q34 12 20 14Q6 12 4 -14Z' },
  // ---- at the ears
  headphones: { slot: 'ears', at: 'drop', box: [-88, -90, 88, 32], c: ['#ff4f7d', '#ffffff', '#2a2536'], z: 0.5, play: 'pop', art: 'la12 M-65 -12C-68 -62 -36 -79 0 -79C36 -79 68 -62 65 -12|lA8 M-65 -12C-68 -62 -36 -79 0 -79C36 -79 68 -62 65 -12|ha3 M-52 -48Q-38 -70 -8 -76|=c M52 -20Q48 4 54 22Q60 24 62 20V-18Q58 -24 52 -20Z|=a M60 -22Q82 -24 82 2Q82 26 60 24Q56 0 60 -22Z|=b o 71 1 6 11' },
  earbuds: { slot: 'ears', at: 'drop', box: [-68, -16, 68, 26], c: ['#ffffff'], z: 0.7, play: 'pop', art: '=a o 57 -4 7.5 8|=a M53 0L51 20Q55 24 59 20L62 2Z|=K o 58 -5 2.2 3' },
  earmuffs: { slot: 'ears', at: 'drop', box: [-88, -88, 88, 26], c: ['#ffe9f1', '#ff8fb8'], z: 0.6, play: 'pop', art: 'lb6 M-64 -8C-68 -62 -36 -78 0 -78C36 -78 68 -62 64 -8|=a o 68 -2 17 20|=la1.4 M60 -10L64 -4|=la1.4 M74 -12L71 -5|=la1.4 M62 10L66 5' },
  hoops: { slot: 'rings', at: 'ears', box: [-13, -4, 13, 30], c: ['#ffcf3f'], of: { pearl: ['#d9dfee'], cherry: ['#3f9c4b', '#e0193c'] }, z: 0.4, play: 'swing', art: { hoop: 'la5 M-9 12A9 11 0 1 1 9 12A9 11 0 1 1 -9 12|lA3 M-9 12A9 11 0 1 1 9 12A9 11 0 1 1 -9 12|lw1.4 M-6 7Q-3 3 1 3', star: 'la1.4 M0 0V8|a M0 6L3 14L11 14L5 19L7 27L0 22L-7 27L-5 19L-11 14L-3 14Z', pearl: 'la1.4 M0 0V8|w o 0 14 7', cherry: 'la1.4 M0 0Q-5 8 -5 15|la1.4 M0 0Q6 8 6 13|b o -5 19 5.5|b o 6 17 5.5' } },
  // ---- around what would be her neck
  choker: { slot: 'choker', at: 'drop', box: [-60, 20, 60, 72], c: ['#1c1824', '#ff5f8f'], z: 0.85, play: 'pop', art: { heart: 'a M-55 26Q0 62 55 26L52 33Q0 70 -52 33Z|b M0 66C-13 57 -9 47 0 53C9 47 13 57 0 66Z', pearl: '=w o 51 30 4|=w o 43 36 4|=w o 34 41 4|=w o 24 45 4|=w o 13 48 4.2|w o 0 49 4.6', spikes: 'a M-55 26Q0 62 55 26L52 35Q0 72 -52 35Z|=w M14 47L20 58L23 44Z|=w M34 38L42 48L42 33Z|w M-5 49L0 61L5 49Z' } },
  scarf: { slot: 'neck', at: 'drop', box: [-66, 14, 70, 108], c: ['#e8504c', '#fff0da'], z: 0.9, play: 'swing', art: 'a M20 50L16 98Q28 104 40 98L42 46Z|lB4 M18 78L41 77|lB4 M17 88L40 88|a M-60 18Q0 66 60 18Q66 30 58 38Q0 84 -58 38Q-66 30 -60 18Z|lB4 M-40 38L-34 52|lB4 M-6 49L-5 65|lB4 M30 43L36 56|a M14 46Q30 40 44 48Q46 60 34 64Q18 64 14 46Z' },
  necklace: { slot: 'neck', at: 'drop', box: [-60, 16, 60, 88], c: ['#ffcf3f', '#ff3d6e'], z: 0.86, play: 'swing', art: NECKLACES },
  tie: { slot: 'neck', at: 'drop', box: [-28, 32, 28, 100], c: ['#d6324a', '#ffffff'], z: 0.9, play: 'swing', art: { tie: 'a M-7 48L-13 84L0 96L13 84L7 48Z|a M-9 38H9L6 50H-6Z|lB2.6 M-10 66L8 58|lB2.6 M-11 78L11 68', bow: '=a M2 46C12 32 24 34 24 46C24 58 12 60 2 46Z|a o 0 46 5 6|=la1.3 M6 46L16 44' } },
  lei: { slot: 'neck', at: 'drop', box: [-68, 14, 68, 82], c: ['#ff7ab8', '#ffd257', '#ffffff'], z: 0.9, play: 'swing', art: '=a o 57 26 9|=b o 57 26 3|=c o 46 40 9|=b o 46 40 3|=a o 32 52 9|=b o 32 52 3|=c o 16 60 9|=b o 16 60 3|a o 0 63 9.5|b o 0 63 3.4' },
  // ---- clothes, around the lower half of the drop
  hoodie: { slot: 'body', at: 'drop', box: [-76, 0, 76, 84], c: ['#5b5bd6', '#ffffff'], z: 0.8, play: 'pop', art: { plain: `a M-64 14C-46 36 -24 46 0 46C24 46 46 36 64 14C70 40 52 66 34 73Q0 82 -34 73C-52 66 -70 40 -64 14Z|la1.6 M-61 24C-40 46 -20 54 0 54C20 54 40 46 61 24|la1.6 M-24 76L-18 62H18L24 76|lB2.6 M-10 52Q-13 60 -11 67|lB2.6 M10 52Q13 60 11 67|B t 0 70 9`, zip: 'a M-64 14C-46 36 -24 46 0 46C24 46 46 36 64 14C70 40 52 66 34 73Q0 82 -34 73C-52 66 -70 40 -64 14Z|la1.6 M-61 24C-40 46 -20 54 0 54C20 54 40 46 61 24|lb2.4 M0 48V78|b M-2.5 54H2.5V61H-2.5Z' } },
  hood: { slot: 'hood', at: 'drop', behind: true, box: [-88, -92, 88, 60], c: ['#5b5bd6'], art: 'a M-66 46C-92 -20 -66 -88 0 -88C66 -88 92 -20 66 46Q0 66 -66 46Z|=la1.6 M56 -60Q80 -20 66 40' },
  jacket: { slot: 'body', at: 'drop', box: [-78, -2, 78, 84], c: ['#201d29', '#c9d2e6', '#ffffff'], of: { varsity: ['#c92a3a', '#ffffff', '#f4ead6'], track: ['#2456c9', '#ffffff'], suit: ['#23283a', '#c9d2e6', '#ffffff'], denim: ['#5b86c9', '#e6b45a', '#ffffff'] }, z: 0.8, play: 'pop', art: {
    leather: 'c M-34 34Q0 54 34 34L22 76Q0 80 -22 76Z|=a M66 6C74 38 56 68 32 75L8 78C14 62 20 50 34 34C46 30 58 18 66 6Z|=a M66 6L38 24L20 54L34 52L30 44L58 24Z|=lb2 M12 76Q18 60 26 52|=lb2 M42 58L54 50|=B o 48 34 1.8',
    varsity: 'c M-30 38Q0 54 30 38L16 78H-16Z|=a M64 8C74 38 56 68 32 75L6 79C8 60 14 48 28 38C44 32 56 20 64 8Z|=b M64 8L60 18C48 34 32 44 18 52L28 38C44 32 56 20 64 8Z|=lB3 M34 74Q54 66 64 48|=b o 12 62 2.6|=b o 9 72 2.6|B t 36 55 17',
    track: 'a M-64 12C-46 34 -24 44 0 44C24 44 46 34 64 12C72 38 54 66 34 73Q0 82 -34 73C-54 66 -72 38 -64 12Z|a M-26 36Q0 50 26 36L22 52Q0 60 -22 52Z|lb2.6 M0 50V79|=lB3.4 M62 24Q60 50 42 68|=lB3.4 M55 30Q53 52 36 70',
    suit: 'w M-32 36Q0 54 32 36L10 78H-10Z|=a M64 8C74 38 56 68 32 75L4 80C6 66 12 54 32 36C46 30 56 20 64 8Z|=a M44 26L20 56L30 58L28 50L50 34Z|=B o 9 70 2.2',
    denim: 'c M-30 38Q0 54 30 38L16 78H-16Z|=a M64 8C74 38 56 68 32 75L6 79C8 60 14 48 28 38C44 32 56 20 64 8Z|=a M56 18L30 34L24 50L46 42L60 28Z|=lb1.6 M8 76Q10 62 18 52|=lb1.6 M36 58H52V50|=b o 44 54 2.2',
  } },
  dress: { slot: 'body', at: 'drop', box: [-100, 10, 100, 104], c: ['#ff7ab0', '#ffffff'], z: 0.8, play: 'swing', art: { flared: 'a M-58 18C-40 40 -20 46 0 46C20 46 40 40 58 18C62 36 72 60 94 84Q82 96 68 90Q54 102 38 94Q20 104 0 96Q-20 104 -38 94Q-54 102 -68 90Q-82 96 -94 84C-72 60 -62 36 -58 18Z|=la1.5 M30 52Q44 74 50 94|=la1.5 M12 56Q18 78 20 97|b M-60 22C-40 44 -20 51 0 51C20 51 40 44 60 22L61 30C42 52 20 59 0 59C-20 59 -42 52 -61 30Z', tutu: 'c M-62 40Q-96 62 -98 78Q0 104 98 78Q96 62 62 40Z|b M-60 38Q-88 54 -90 68Q0 92 90 68Q88 54 60 38Z|a M-58 18C-40 40 -20 46 0 46C20 46 40 40 58 18C62 34 60 46 52 56Q0 74 -52 56C-60 46 -62 34 -58 18Z', gown: 'a M-52 26C-36 42 -18 47 0 47C18 47 36 42 52 26C56 44 78 70 90 98Q0 108 -90 98C-78 70 -56 44 -52 26Z|=la1.4 M24 52Q44 74 54 99|lb2 M-50 34Q0 62 50 34|w o -22 70 1.8|w o 14 64 1.8|w o 34 84 1.8|w o -46 88 1.8|w o -2 86 1.8' } },
  coat: { slot: 'body', at: 'drop', box: [-88, 2, 88, 106], c: ['#c79a6b', '#5b3a22', '#ffffff'], z: 0.8, play: 'pop', art: 'c M-26 38Q0 52 26 38L14 60H-14Z|a M-66 10C-50 32 -36 38 -24 40L0 62L24 40C36 38 50 32 66 10C76 40 78 74 82 98Q0 110 -82 98C-78 74 -76 40 -66 10Z|=a M52 24L22 40L6 60L20 62L48 38Z|la1.6 M4 62V104|b o 14 72 3|b o 14 86 3|b o -8 72 3|b o -8 86 3' },
  sailor: { slot: 'body', at: 'drop', box: [-74, 6, 74, 84], c: ['#ffffff', '#27408b', '#ff4f5e'], z: 0.8, play: 'pop', art: 'a M-62 16C-44 38 -22 47 0 47C22 47 44 38 62 16C68 40 52 66 34 73Q0 82 -34 73C-52 66 -68 40 -62 16Z|=b M62 14C50 32 26 44 0 58L-1 66C28 58 54 44 66 26Z|=lw1.8 M60 26C44 42 22 52 4 60|=c M0 60C12 52 22 56 20 64C18 72 8 70 0 62Z|c M-4 62L-10 78L0 72L10 78L4 62Z' },
  stripes: { slot: 'body', at: 'drop', box: [-74, 6, 74, 84], c: ['#ffffff', '#27408b'], z: 0.8, play: 'pop', art: 'a M-62 16C-44 38 -22 47 0 47C22 47 44 38 62 16C68 40 52 66 34 73Q0 82 -34 73C-52 66 -68 40 -62 16Z|lB3.6 M-63 28C-42 50 -20 57 0 57C20 57 42 50 63 28|lB3.6 M-58 42C-40 60 -20 66 0 66C20 66 40 60 58 42|lB3.6 M-48 58Q-24 74 0 74Q24 74 48 58' },
  overalls: { slot: 'body', at: 'drop', box: [-74, 10, 74, 84], c: ['#4a78c9', '#ffd257'], z: 0.8, play: 'pop', art: 'a M-60 38C-40 52 -30 50 -26 50L-24 42Q0 52 24 42L26 50C30 50 40 52 60 38C58 58 46 68 34 73Q0 82 -34 73C-46 68 -58 58 -60 38Z|=a M22 48L46 22L54 26L30 54Z|=b o 26 50 3.4|la1.6 M-12 56H12V68Q0 73 -12 68Z' },
  sash: { slot: 'neck', at: 'drop', box: [-66, -10, 66, 76], c: ['#ffd257', '#d6324a'], z: 0.88, play: 'pop', art: 'a M-62 -4L-52 -10Q-10 30 48 48L38 62Q-22 42 -62 -4Z|B t/33 1 37 11' },
  // ---- under her
  gloves: { slot: 'hands', at: 'drop', box: [-94, 2, 94, 58], c: ['#ffffff', '#ff5f8f'], z: 1.02, play: 'flap', art: '=a M60 40C54 34 54 24 60 19Q56 9 62 7Q67 6 69 15Q71 5 77 6Q82 8 79 17Q87 12 90 18Q91 24 84 28Q88 38 79 43Z|=la1.6 M66 22L68 28|=la1.6 M74 22L74 28|=b M57 39Q70 33 82 41Q85 49 80 53Q69 47 60 51Q54 46 57 39Z|=hw1.8 M61 26Q61 22 64 20' },
  trainers: { slot: 'feet', at: 'feet', box: [-54, 50, 54, 88], c: ['#ffffff', '#ff3d5a', '#1c1d26'], z: 0.6, play: 'stomp', art: '=a M8 60Q10 54 18 56L30 58Q46 62 48 74H6Z|=c M5 73H49Q51 82 44 83H9Q3 82 5 73Z|=lb3 M18 72L26 61|=lb3 M25 73L32 63|=lw1.6 M9 79H45' },
  heels: { slot: 'feet', at: 'feet', box: [-54, 50, 54, 92], c: ['#e8234a'], z: 0.6, play: 'stomp', art: '=a M8 58Q10 52 16 56Q28 64 44 80Q50 86 44 87H32Q24 74 14 72L12 88H8Q6 72 8 58Z|=ha2.4 M18 62Q28 68 38 80' },
  boots: { slot: 'feet', at: 'feet', box: [-54, 46, 54, 90], c: ['#2a2430', '#c9d2e6'], z: 0.6, play: 'stomp', art: '=a M8 52H28V66Q46 66 48 78H6Q7 64 8 52Z|=k M5 77H49V86H5Z|=lb2 M12 58H24|=lb2 M12 64H25' },
  wings: { slot: 'wings', at: 'drop', behind: true, box: [-142, -76, 142, 56], c: ['#ffffff', '#cfe0ff'], of: { bat: ['#4b2a6b'], butterfly: ['#ff8f3f', '#ffcf5c'] }, play: 'flap', art: { angel: '=b M48 10C70 50 116 48 126 22C112 26 104 22 100 16C118 14 134 -8 132 -28C120 -14 108 -14 102 -16C120 -28 130 -50 122 -68C100 -40 62 -44 46 -18Z|=a M46 6C66 34 104 30 114 8C100 12 92 8 90 2C106 0 120 -16 120 -34C108 -20 98 -20 92 -22C106 -32 114 -46 110 -60C92 -38 60 -40 46 -18Z', bat: '=a M46 -8C70 -40 100 -58 134 -58C120 -42 122 -30 130 -14C114 -16 106 -8 106 6C92 -4 80 2 76 18C66 6 54 8 46 14Z|=la1.6 M50 -4Q88 -40 130 -56|=la1.6 M52 0Q80 -20 106 4', butterfly: '=a M46 -8C64 -66 124 -80 132 -44C136 -14 92 0 48 2Z|=b M48 4C84 0 116 14 104 40C90 62 58 40 48 12Z|=lw3 M74 -30Q96 -52 114 -44|=w o 86 22 5' } },
  cape: { slot: 'wings', at: 'drop', behind: true, box: [-104, 0, 104, 112], c: ['#d6263c', '#8a1226'], play: 'swing', art: 'a M-54 16Q0 40 54 16C70 46 88 78 98 100Q74 110 52 100Q26 112 0 102Q-26 112 -52 100Q-74 110 -98 100C-88 78 -70 46 -54 16Z|=la1.6 M30 40Q46 72 52 98' },
  // ---- make-up
  lips: { slot: 'lips', at: 'mouth', box: [-22, -12, 22, 14], c: ['#e8174b'], z: 0.94, play: 'pop', art: 'lA0.1 M0 0' }, // the mouth itself takes the colour (paint below)
  freckles: { slot: 'cheeks', at: 'cheeks', box: [-10, -8, 10, 8], c: ['#b0603a'], z: 0.94, art: 'A o -5 -2 1.3|A o 0 1.6 1.3|A o 5 -1 1.3|A o -2 -4.6 1|A o 3 4.6 1' },
  sticker: { slot: 'cheeks', at: 'cheeks', box: [-10, -10, 10, 10], c: ['#ff3d6e'], z: 0.94, play: 'pop', art: { heart: 'a M0 7C-13 -2 -8 -10 0 -4C8 -10 13 -2 0 7Z', star: 'a M0 -8L2.4 -2.6L8 -2L3.8 2L5 8L0 5L-5 8L-3.8 2L-8 -2L-2.4 -2.6Z', tear: 'w M0 -7Q6 1 4 5Q0 9 -4 5Q-6 1 0 -7Z' } },
  // ---- props: around the point where they are held
  phone: { slot: 'prop', at: 'front', box: [-21, -44, 21, 34], c: ['#1c1d26', '#7ad0ff', '#ff5f8f'], play: 'shake', art: { smart: 'a M-15 -38Q-15 -42 -11 -42H11Q15 -42 15 -38V24Q15 28 11 28H-11Q-15 28 -15 24Z|b1 M-12 -37H12V20H-12Z|c M0 -4C-10 -11 -6 -18 0 -13C6 -18 10 -11 0 -4Z|lw2 M-7 6H7|lw2 M-7 11H3|w o 0 24 1.8', call: 'a M-15 -38Q-15 -42 -11 -42H11Q15 -42 15 -38V24Q15 28 11 28H-11Q-15 28 -15 24Z|b1 M-12 -37H12V20H-12Z|w o 0 -20 8|C M-8 -4H8V2H-8Z|w o -6 12 4|C o 6 12 4', flip: 'c M-13 -42Q0 -46 13 -42V-10H-13Z|b1 M-9 -37H9V-17H-9Z|a M-13 -8H13V24Q0 30 -13 24Z|w o -6 0 2|w o 0 0 2|w o 6 0 2|w o -6 7 2|w o 0 7 2|w o 6 7 2|w o -6 14 2|w o 0 14 2|w o 6 14 2|la2 M-13 -9H13' } },
  slush: { slot: 'prop', at: 'mouth', box: [-24, -48, 28, 42], c: ['#e8234a', '#ffffff', '#ff8fa8'], play: 'bounce', art: 'lB4.5 M2 -14L12 -44L22 -46|a M-19 -10Q-18 -28 0 -30Q18 -28 19 -10Z|W o -8 -20 2.4|W o 6 -23 2.4|W o 10 -15 1.8|W o -2 -14 1.8|b M-20 -11H20L14 34Q0 40 -14 34Z|A M-17 2L-15 20Q0 26 15 20L17 2Q0 8 -17 2Z|a M-3 10Q-9 16 -4 20Q0 22 1 17Q3 23 8 20Q12 14 5 10Q1 12 -3 10Z' },
  popsicle: { slot: 'prop', at: 'mouth', box: [-24, -46, 24, 40], c: ['#ffb8d2', '#fff3da', '#d9a066'], play: 'bounce', art: { twin: '=c M7 18H13V36Q10 40 7 36Z|a M-20 -30Q-20 -42 -10 -42Q-1 -42 0 -34Q1 -42 10 -42Q20 -42 20 -30V20H-20Z|la2 M0 -34V20|=ha3 M15 -32V-6|=b M1 6Q6 12 10 6Q15 12 20 6V20H1Z', single: 'c M-3 18H4V36Q0 40 -3 36Z|a M-14 -28Q-14 -42 0 -42Q14 -42 14 -28V20H-14Z|=la1.6 M5 -30V8|ha3 M-9 -30V-8' } },
  icecream: { slot: 'prop', at: 'mouth', box: [-24, -50, 24, 42], c: ['#ff9ec7', '#e0a45c', '#fff3da'], play: 'bounce', art: 'b M-14 -6L0 40L14 -6Z|lb1.4 M-10 6L6 20|lb1.4 M-4 -4L10 8|lb1.4 M10 2L-6 18|a M-19 -6Q-22 -22 -8 -26Q-6 -44 4 -42Q18 -40 14 -26Q24 -20 19 -6Q14 0 9 -4Q4 2 0 -4Q-6 2 -10 -4Q-15 0 -19 -6Z|b M6 -40L14 -48L17 -36Z|C o -6 -16 1.8|C o 5 -20 1.8|C o 2 -32 1.8' },
  lollipop: { slot: 'prop', at: 'mouth', box: [-22, -46, 22, 40], c: ['#ff4f7d', '#ffffff'], play: 'spin', art: { swirl: 'lW4.5 M0 -8V38|a o 0 -22 19|lW3.4 M0 -22Q6 -30 10 -22Q10 -10 -2 -10Q-16 -12 -13 -26Q-8 -38 4 -37', heart: 'lW4.5 M0 -8V38|a M0 -2C-28 -20 -20 -42 -6 -40Q-1 -39 0 -34Q1 -39 6 -40C20 -42 28 -20 0 -2Z|ha3.4 M-13 -30Q-13 -34 -9 -35' } },
  coffee: { slot: 'prop', at: 'mouth', box: [-22, -38, 26, 36], c: ['#ffffff', '#6b3f22', '#2fae7a'], play: 'bounce', art: { cup: 'b M-17 -22H17V-28Q0 -34 -17 -28Z|a M-16 -22H16L12 28Q0 34 -12 28Z|b M-15 -8H15L13 12H-13Z|c o 0 2 6', mug: 'la5 M16 -8Q28 -8 24 6Q20 14 13 14|a M-17 -20H17V14Q17 28 0 28Q-17 28 -17 14Z|B o 0 -20 16 4|lw3 M-5 -28Q-9 -33 -4 -37|lw3 M5 -28Q1 -33 6 -37' } },
  wine: { slot: 'prop', at: 'mouth', box: [-20, -42, 20, 40], c: ['#c4163c', '#e9f3ff'], play: 'swing', art: { wine: 'b M-15 -38H15Q18 -8 3 -4V30L12 35H-12L-3 30V-4Q-18 -8 -15 -38Z|A M-14.5 -24H14.5Q13 -9 0 -8Q-13 -9 -14.5 -24Z|lw2.4 M-10 -32V-26', cocktail: 'b M-18 -34H18L2 -8V30L12 35H-12L-2 30V-8Z|A M-13 -27H13L0 -10Z|a o 10 -34 5|lb2 M4 -14L16 -40' } },
  cake: { slot: 'prop', at: 'front', box: [-32, -48, 32, 28], c: ['#ffd9e6', '#ff5f8f', '#ffe14d'], play: 'bounce', art: 'lb4 M0 -16V-32|c M0 -46Q7 -36 0 -32Q-7 -36 0 -46Z|a M-26 -12H26V20Q0 28 -26 20Z|b M-28 -14Q0 -22 28 -14V-4Q22 4 16 -3Q10 5 4 -2Q-2 5 -8 -3Q-14 5 -20 -3Q-26 4 -28 -4Z|=c o 14 11 2.6|c o 0 13 2.6' },
  cherry: { slot: 'prop', at: 'mouth', box: [-24, -36, 24, 26], c: ['#e0193c', '#3f9c4b'], play: 'swing', art: 'lb3 M2 -30Q-10 -16 -10 2|lb3 M2 -30Q12 -18 11 0|b M2 -30Q14 -40 22 -30Q14 -22 2 -30Z|a o -10 11 11.5|a o 11 9 11.5|hw3 M-15 7Q-14 4 -11 3|hw3 M6 5Q7 2 10 1' },
  mic: { slot: 'prop', at: 'mouth', box: [-14, -34, 14, 44], c: ['#2a2536', '#c9d2e6', '#ff4f7d'], play: 'spin', art: { hand: 'a M-6 -10H6L4 38Q0 42 -4 38Z|c M-7 -12H7V-6H-7Z|b o 0 -20 12 13|lb1.2 M-10 -26L6 -9|lb1.2 M-5 -31L11 -14|lb1.2 M10 -26L-6 -9|lb1.2 M5 -31L-11 -14|w o 0 8 1.8', retro: 'b M-11 -30Q0 -36 11 -30V-8Q0 -2 -11 -8Z|=lb2 M11 -24H-11|lb2 M-11 -17H11|lb2 M-11 -11H11|a M-3 -6H3V40H-3Z' } },
  umbrella: { slot: 'over', at: 'over', box: [-76, -62, 76, 82], c: ['#ff5f6e', '#ffffff', '#6b4a35'], play: 'spin', art: { open: 'lc4 M0 -52V66Q0 78 10 76Q16 74 15 66|a M-72 0C-66 -40 -34 -56 0 -56C34 -56 66 -40 72 0Q60 -12 48 0Q36 -12 24 0Q12 -12 0 0Q-12 -12 -24 0Q-36 -12 -48 0Q-60 -12 -72 0Z|=la1.8 M4 -55Q22 -34 24 -2|=la1.8 M8 -54Q42 -38 48 -2|ha4 M-50 -26Q-38 -42 -18 -48|c o 0 -57 3', clear: 'lc4 M0 -52V66Q0 78 10 76Q16 74 15 66|lb3 M-72 0C-66 -40 -34 -56 0 -56C34 -56 66 -40 72 0Q60 -12 48 0Q36 -12 24 0Q12 -12 0 0Q-12 -12 -24 0Q-36 -12 -48 0Q-60 -12 -72 0Z|=lb1.6 M4 -55Q22 -34 24 -2|lw4 M-50 -26Q-38 -42 -18 -48' } },
  balloon: { slot: 'over2', at: 'balloon', box: [-28, -40, 28, 78], c: ['#ff4f6e'], play: 'bounce', art: { round: 'lw1.4 M0 26Q10 44 0 58Q-8 68 2 76|a M0 24C-30 14 -28 -36 0 -36C28 -36 30 14 0 24Z|a M-4 30L0 23L4 30Z|lw4 M-13 -20Q-10 -27 -4 -29', heart: 'lw1.4 M0 26Q10 44 0 58Q-8 68 2 76|a M0 26C-34 4 -30 -34 -10 -32Q-2 -31 0 -23Q2 -31 10 -32C30 -34 34 4 0 26Z|lw4 M-18 -16Q-17 -23 -11 -24' } },
  rose: { slot: 'prop', at: 'mouth', box: [-24, -46, 24, 44], c: ['#e0193c', '#3f9c4b'], of: { daisy: ['#ffffff', '#3f9c4b', '#ffc93d'], tulip: ['#ff7a4f', '#3f9c4b'] }, play: 'swing', art: { rose: 'lb4 M0 -8Q3 14 0 40|b M1 18Q16 6 21 16Q14 28 1 24Z|b M0 26Q-14 16 -19 26Q-12 36 0 31Z|a M-17 -24Q-17 -6 0 -6Q17 -6 17 -24Q12 -30 8 -26Q0 -40 -8 -26Q-12 -30 -17 -24Z|la1.8 M-8 -26Q-2 -12 8 -26|a o 0 -29 8 7|la1.6 M-4 -30Q0 -35 4 -30Q2 -25 -2 -27', tulip: 'lb4 M0 -8V40|b M0 32Q-18 20 -16 2Q-4 12 0 32Z|a M-14 -32L-6 -22L0 -38L6 -22L14 -32Q20 -6 0 -5Q-20 -6 -14 -32Z', daisy: 'lb3.4 M0 -8V40|w o 0 -36 6 8|w o 0 -8 6 8|w o -14 -22 8 6|w o 14 -22 8 6|=w o 10 -32 6.5|=w o 10 -12 6.5|C o 0 -22 7' } },
  bouquet: { slot: 'prop', at: 'front', box: [-34, -44, 34, 40], c: ['#ff7ab0', '#fff0da', '#6fbf7a'], play: 'bounce', art: 'c M-26 -8Q0 -24 26 -8L10 14H-10Z|b M-26 -2L26 -2L6 36H-6Z|la0.1 M0 0|a o -16 -18 10|a o 16 -18 10|w o 0 -28 11|a o 0 -10 10|=B o 16 -18 3.6|C o 0 -28 3.8|B o 0 -10 3.6|a M-10 12Q0 18 10 12L12 20Q0 25 -12 20Z' },
  heart: { slot: 'prop', at: 'front', box: [-34, -34, 34, 32], c: ['#ff2f5e'], play: 'beat', art: { full: 'a2.4 M0 28C-44 0 -32 -32 -12 -30Q-3 -29 0 -20Q3 -29 12 -30C32 -32 44 0 0 28Z|lw5 M-20 -14Q-19 -21 -12 -22', broken: 'a2.4 M-3 24C-44 0 -34 -32 -14 -30Q-6 -29 -4 -20L4 -8L-7 2L2 12Z|a2.4 M4 26C44 2 38 -30 16 -30Q6 -29 4 -20L12 -8L1 2L10 12Z', wings: '=w M20 -6Q32 -26 34 -12Q34 6 18 6Z|a2.4 M0 26C-32 4 -26 -24 -10 -24Q-2 -23 0 -15Q2 -23 10 -24C26 -24 32 4 0 26Z|lw4 M-14 -10Q-13 -16 -8 -17' } },
  star: { slot: 'prop', at: 'front', box: [-34, -36, 34, 34], c: ['#ffd93b'], play: 'spin', art: { star: 'a2.4 M0 -32L9 -11L31 -9L14 6L19 28L0 16L-19 28L-14 6L-31 -9L-9 -11Z|lw4 M-7 -10L-13 -8', wand: 'lw4.5 M0 8L-8 33|a M0 -32L8 -14L27 -12L13 1L17 19L0 10L-17 19L-13 1L-27 -12L-8 -14Z|lw3.4 M-6 -12L-11 -11' } },
  moon: { slot: 'over2', at: 'balloon', box: [-34, -36, 34, 36], c: ['#ffe28a'], play: 'swing', art: 'a2 M10 -32A32 32 0 1 0 28 16A26 26 0 0 1 10 -32Z|lA0.1 M0 0|la1.6 M-16 2Q-13 6 -9 3|A o -16 -10 2' },
  clock: { slot: 'prop', at: 'front', box: [-32, -42, 32, 34], c: ['#ff5f5f', '#ffffff', '#2a2536'], of: { pocket: ['#e2b13c', '#fff8ea'], hourglass: ['#f0b35a', '#eaf4ff', '#7a4b2a'] }, play: 'shake', art: { alarm: '=a o 16 -30 9 7|=lc4 M14 22L20 31|a o 0 0 27|b1.5 o 0 0 21|lK3 M0 0V-14|lK3 M0 0L10 5|K o 0 0 2.4|=lK2 M17 0H15|lK2 M0 -18V-16|lK2 M0 18V16', pocket: 'la3 M0 -26Q4 -40 14 -38|a o 0 0 26|b1.5 o 0 0 20|lK2.6 M0 0V-13|lK2.6 M0 0L9 6|K o 0 0 2.2', hourglass: 'c M-20 -32H20V-26H-20ZM-20 26H20V32H-20Z|b M-16 -26H16Q16 -8 3 0Q16 8 16 26H-16Q-16 8 -3 0Q-16 -8 -16 -26Z|A M-11 -14H11Q8 -4 0 0Q-8 -4 -11 -14ZM-13 25Q-10 14 0 12Q10 14 13 25Z' } },
  ring: { slot: 'prop', at: 'front', box: [-26, -36, 26, 30], c: ['#ffcf3f', '#bfeaff'], play: 'flash', art: { diamond: 'la6.5 M-17 10A17 17 0 1 1 17 10A17 17 0 1 1 -17 10|lA4.4 M-17 10A17 17 0 1 1 17 10A17 17 0 1 1 -17 10|b M-13 -20L-8 -29H8L13 -20L0 -6Z|lb1.4 M-13 -20H13|lb1.4 M-5 -20L0 -7L5 -20|lw2 M-6 -26H0', box: 'k M-22 2H22V24Q0 30 -22 24Z|b M-22 2Q0 10 22 2L18 -24Q0 -32 -18 -24Z|a o 0 -4 9|b M-5 -14L0 -20L5 -14L0 -9Z' } },
  lipstick: { slot: 'prop', at: 'mouth', box: [-12, -40, 12, 34], c: ['#e8174b', '#ffcf3f', '#201d29'], play: 'draw', art: 'c M-9 6H9V30Q0 33 -9 30Z|b M-8 -8H8V7H-8Z|a M-6 -8V-26Q0 -38 6 -32V-8Z|ha2.4 M-2 -26V-12' },
  camera: { slot: 'prop', at: 'front', box: [-34, -32, 34, 28], c: ['#2a2536', '#c9d2e6', '#7ad0ff'], play: 'flash', art: { photo: 'b M-10 -26H10L14 -18H-14Z|a M-30 -18H30Q32 -18 32 -14V20Q32 24 28 24H-28Q-32 24 -32 20V-14Q-32 -18 -30 -18Z|b M-31 -10H31V-4H-31Z|b o 0 4 15|c o 0 4 10|lw3 M-5 0Q-3 -4 1 -4|w o 23 -13 2.6', polaroid: 'w M-26 -20Q-26 -26 -20 -26H20Q26 -26 26 -20V18H-26Z|b M-28 16H28V25H-28Z|a o 0 -4 13|c o 0 -4 8|k M12 -22H22V-15H12Z|lw2.4 M-4 -7Q-3 -10 0 -10' } },
  photo: { slot: 'prop', at: 'front', box: [-26, -32, 26, 32], c: ['#ffd9a8', '#ff7ab0'], play: 'swing', art: 'w M-22 -28H22V28H-22Z|A M-18 -24H18V12H-18Z|b M0 4C-14 -6 -9 -17 0 -11C9 -17 14 -6 0 4Z|lk1.4 M-10 20H10' },
  letter: { slot: 'prop', at: 'front', box: [-32, -24, 32, 24], c: ['#fff3da', '#ff4f6e'], play: 'bounce', art: 'a M-28 -20H28V20H-28Z|la1.8 M-28 -20L0 4L28 -20|la1.4 M-28 20L-8 -2|la1.4 M28 20L8 -2|b M0 11C-12 2 -8 -7 0 -1C8 -7 12 2 0 11Z' },
  gift: { slot: 'prop', at: 'front', box: [-30, -40, 30, 30], c: ['#5fc8ff', '#ff4f6e'], play: 'shake', art: '=b M2 -20C10 -40 28 -36 22 -22Q14 -16 2 -20Z|a M-22 -8H22V26H-22Z|a M-26 -20H26V-6H-26Z|B M-5 -20H5V26H-5Z' },
  mirror: { slot: 'prop', at: 'front', box: [-24, -46, 24, 44], c: ['#ff9ec7', '#dff3ff'], play: 'flash', art: 'a M-4 4H4L5 40Q0 44 -5 40Z|a o 0 -16 21 24|b1.4 o 0 -16 16 19|lw4 M-7 -22L3 -32|lw3 M-3 -12L9 -24' },
  book: { slot: 'prop', at: 'front', box: [-34, -26, 34, 26], c: ['#7a5bd6', '#fff8ea'], play: 'bounce', art: { open: 'a M-32 -16Q-14 -24 0 -14Q14 -24 32 -16V20Q14 12 0 22Q-14 12 -32 20Z|=b M2 -12Q16 -20 29 -14V14Q14 8 2 17Z|=lk1.2 M7 -6Q16 -11 24 -8|=lk1.2 M7 1Q16 -4 24 -1|=lk1.2 M7 8Q14 4 20 5', diary: 'a M-20 -24H18Q22 -24 22 -20V20Q22 24 18 24H-20Z|la2 M-13 -24V24|c M4 8C-8 0 -4 -9 4 -3C12 -9 16 0 4 8Z|b M22 -4H28V4H22Z' } },
  paper: { slot: 'prop', at: 'front', box: [-28, -34, 28, 34], c: ['#ffffff', '#ff2f4e'], play: 'shake', art: { score: 'a M-24 -30H24V30H-24Z|lk1.1 M-17 14H17|lk1.1 M-17 21H8|B t 0 -8 21 100|lB3 M-18 4Q0 9 18 3', blank: 'a M-24 -30H24V30H-24Z|la1.2 M-24 -18H24', ticket: 'b M-26 -14H26V-4Q20 0 26 4V14H-26V4Q-20 0 -26 -4Z|W t -2 0 13|lw1.4 M15 -12V12' } },
  sign: { slot: 'prop', at: 'front', box: [-40, -36, 40, 44], c: ['#ffe14d', '#17131f'], play: 'bounce', art: 'lb4.5 M0 14V42|a2.6 M-36 -32H36V14H-36Z|B t 0 -9 21' },
  question: { slot: 'over2', at: 'balloon', box: [-20, -34, 20, 32], c: ['#ffe14d'], play: 'swing', art: { ask: 'la13 M-10 -14Q-10 -26 1 -26Q12 -26 11 -14Q10 -6 1 -2V6|lA8.5 M-10 -14Q-10 -26 1 -26Q12 -26 11 -14Q10 -6 1 -2V6|a2.2 o 1 21 6', shout: 'a2.4 M-8 -30H8L5 6H-5Z|a2.4 o 0 20 7' } },
  suitcase: { slot: 'prop', at: 'side', box: [-30, -44, 30, 30], c: ['#ff8a5b', '#fff0da'], play: 'shake', art: 'la4 M-10 -20V-38H10V-20|a M-26 -20H26V22Q26 26 22 26H-22Q-26 26 -26 22Z|=la2 M12 -20V26|b o 0 4 7|=k o 18 28 3' },
  bag: { slot: 'prop', at: 'side', box: [-26, -42, 26, 28], c: ['#ff7ab0', '#ffd257'], play: 'swing', art: 'la4 M-14 -10Q-14 -38 0 -38Q14 -38 14 -10|a M-22 -12H22L25 22Q0 28 -25 22Z|a M-22 -12H22Q20 6 0 6Q-20 6 -22 -12Z|b o 0 4 4.4' },
  money: { slot: 'prop', at: 'front', box: [-36, -26, 36, 26], c: ['#7fcf8a', '#2f7a45'], of: { coin: ['#ffcf3f', '#9a6a12'] }, play: 'shake', art: { cash: 'a M-24 -22L30 -14L26 14L-28 6Z|a M-30 -8L28 -8V18H-30Z|b1 o -1 5 8|W t -1 5 11 W|=lb1.6 M20 -2V12', coin: 'c M0 0|a o 0 0 22|la2 M0 -16A16 16 0 1 0 0.1 -16|B t 0 0 20 W' } },
  key: { slot: 'prop', at: 'front', box: [-16, -34, 18, 34], c: ['#ffcf3f'], play: 'swing', art: 'a M0 -28C-20 -46 -20 -8 0 -8C20 -8 20 -46 0 -28Z|a M-3 -8H3V30H-3Z|a M3 14H12V20H3ZM3 24H9V30H3Z' },
  flame: { slot: 'over2', at: 'balloon', box: [-24, -40, 24, 30], c: ['#ff5a1f', '#ffc93d'], play: 'shake', art: 'a M0 26C-26 26 -24 -2 -12 -12Q-12 -2 -4 -4C-10 -20 2 -30 4 -38C10 -22 22 -14 20 4C20 18 12 26 0 26Z|b M0 23C-13 23 -12 8 -4 2Q-2 8 3 4Q4 -4 8 -8C14 8 12 23 0 23Z' },
  butterfly: { slot: 'pin2', at: 'balloon', box: [-24, -22, 24, 20], c: ['#7ab8ff', '#ff9ec7'], play: 'flap', art: '=a M2 0C6 -22 22 -22 22 -10C22 0 10 4 2 2Z|=b M2 3C12 4 18 10 12 16C6 18 2 10 2 3Z|k M-1.6 -8H1.6V13H-1.6Z|=lk1.4 M1 -8Q4 -15 8 -16' },
  magnet: { slot: 'prop', at: 'side', box: [-28, -34, 28, 30], c: ['#e8234a', '#dfe6f5'], play: 'shake', art: 'a M-24 -12V4A24 24 0 0 0 24 4V-12H9V4A9 9 0 0 1 -9 4V-12Z|=b M9 -26H24V-11H9Z|lw3 M-17 6Q-15 16 -6 20' },
  arrow: { slot: 'prop', at: 'front', box: [-40, -34, 40, 34], c: ['#ff4f7d', '#c98a4b'], play: 'beat', art: { cupid: 'lb4 M-30 24L22 -18|a M34 -28C18 -32 14 -22 20 -16C16 -10 26 -4 30 -14Q34 -20 34 -28Z|a M-36 28L-34 16L-24 12L-26 24Z', bow: 'lb5 M-16 -30Q22 -26 16 8Q12 26 -18 28|lw1.6 M-16 -30L-18 28|la3 M-34 0H24|a M32 0L20 -7V7Z' } },
  guitar: { slot: 'prop', at: 'belly', box: [-92, -52, 60, 44], c: ['#d9803a', '#2a1a14', '#fff0da'], play: 'strum', art: { acoustic: 'b M-84 -46L-18 -10L-14 -18L-80 -54Z|k M-90 -52L-76 -44L-80 -38L-92 -44Z|a M-24 -22Q-10 -32 4 -20Q14 -16 24 -22Q52 -26 54 6Q50 38 20 34Q4 30 0 22Q-6 14 -18 14Q-34 4 -24 -22Z|b o 8 0 9|lb3 M28 6L36 20|lc1 M-82 -48L32 13|lc1 M-80 -51L35 10', electric: 'b M-84 -46L-18 -8L-14 -16L-80 -54Z|k M-92 -54L-74 -46L-80 -36L-94 -42Z|a M-26 -26L-8 -12Q8 -12 14 -28Q28 -20 26 -10Q50 -8 50 12Q46 32 20 30Q-2 28 -8 14Q-20 14 -30 8Q-22 2 -24 -4Z|c M-10 -2Q14 -2 28 8Q24 20 8 16Z|lb3 M10 0L6 10|lc1 M-82 -48L32 13|lc1 M-80 -51L35 10' } },
  whistle: { slot: 'prop', at: 'mouth', box: [-34, -30, 34, 30], c: ['#ffcf3f', '#e8323c'], play: 'shake', art: 'lb3 M20 6Q34 14 24 27|a M-28 -14H2V-9Q22 -8 22 9Q22 26 5 26Q-11 26 -12 9V-1H-28Z|K M-8 -9H0L-3 0H-9Z|b o 5 9 7.5|w o 3 6.5 2.4|b M-30 -16H-20V1H-30Q-33 -7 -30 -16Z|hw2.2 M8 -4Q17 -2 18 7' },
  sparkler: { slot: 'prop', at: 'side', box: [-26, -38, 26, 40], c: ['#ffe14d', '#ffffff'], play: 'flash', art: 'lk2.4 M0 -10V38|=lA3 M0 -14L20 -28|=lA3 M0 -14L22 -10|=lA3 M0 -14L14 2|lA3 M0 -14V-36|W o 0 -14 6|=B o 24 -30 1.8|=B o 17 5 1.8' },
};
export const NAMES = Object.keys(PIECES);

// ------------------------------------------------------------------ hair

// A hairdo is a front, perhaps a back or a bun, and strands: { from: where it is tied, to: which way it leaves, long, wide, kind }.
const TAIL = { kind: 'hair', long: 104, wide: 17, tie: 1 };
export const HAIR = {
  ponytail: { ways: { high: { front: 'side', tails: [{ ...TAIL, from: [18, -62], to: [0.95, -0.55] }] }, low: { front: 'curtain', tails: [{ ...TAIL, from: [48, 26], to: [0.9, 0.3], long: 74, behind: 1 }] }, side: { front: 'side', tails: [{ ...TAIL, from: [52, -34], to: [1, -0.2], long: 96 }] }, sleek: { front: 'slick', tails: [{ ...TAIL, from: [14, -66], to: [0.8, -0.8], long: 124, wide: 15 }] } } },
  twintails: { ways: { high: { front: 'full', tails: [{ ...TAIL, from: [44, -48], to: [0.95, -0.4], long: 92, wide: 15 }, { ...TAIL, from: [-44, -48], to: [-0.95, -0.4], long: 92, wide: 15 }] }, low: { front: 'curtain', tails: [{ ...TAIL, from: [58, 14], to: [0.8, 0.5], long: 66, wide: 13 }, { ...TAIL, from: [-58, 14], to: [-0.8, 0.5], long: 66, wide: 13 }] } } },
  braids: { ways: { two: { front: 'curtain', tails: [{ ...TAIL, kind: 'braid', from: [57, 12], to: [0.6, 0.8], long: 80, wide: 10 }, { ...TAIL, kind: 'braid', from: [-57, 12], to: [-0.6, 0.8], long: 80, wide: 10 }] }, one: { front: 'side', tails: [{ ...TAIL, kind: 'braid', from: [52, -6], to: [0.8, 0.4], long: 104, wide: 12 }] } } },
  updo: { ways: { bun: { front: 'side', bun: 'top', tails: [] }, space: { front: 'full', bun: 'space', tails: [] } } },
  long: { ways: { straight: { front: 'curtain', tails: [-1, 1].flatMap((s) => [{ kind: 'hair', from: [s * 50, -26], to: [s * 0.5, 0.9], long: 118, wide: 19, behind: 1 }, { kind: 'hair', from: [s * 60, -6], to: [s * 0.35, 1], long: 90, wide: 12 }]) }, bangs: { front: 'full', tails: [-1, 1].flatMap((s) => [{ kind: 'hair', from: [s * 50, -26], to: [s * 0.5, 0.9], long: 118, wide: 19, behind: 1 }, { kind: 'hair', from: [s * 60, 2], to: [s * 0.35, 1], long: 78, wide: 12 }]) } } },
  bob: { ways: { bangs: { front: 'full', back: 'bob', tails: [] }, side: { front: 'side', back: 'bob', tails: [] }, parted: { front: 'curtain', back: 'bob', tails: [] } } },
  short: { ways: { messy: { front: 'messy', tails: [] }, side: { front: 'side', tails: [] }, slick: { front: 'slick', tails: [] } } },
};

// ------------------------------------------------------------------ what a plan says

const LOOK = /^([+\-~!]?)\s*([a-z0-9]+)((?:[:/][a-z0-9]+)*)((?:\s*#[0-9a-f]{6})*)(?:\s*@([a-z]+))?(?:\s*["']([^"'<>&]{0,12})["'])?/i;
const SAME = { tracksuit: ['jacket', 'track'], suit: ['jacket', 'suit'], earphones: ['earbuds'], airpods: ['earbuds'], earring: ['hoops'], earrings: ['hoops'], bun: ['updo', 'bun'], pigtails: ['twintails'], sneakers: ['trainers'], microphone: ['mic'], bow: ['ribbon'], hat: ['bucket'], gown: ['dress', 'gown'], tutu: ['dress', 'tutu'], pearls: ['necklace', 'pearls'], tiara: ['crown', 'tiara'] }; // other words for it
const HELD = new Set(['prop', 'over', 'over2', 'pin2']); // what she holds or what floats beside her is there for its moment, however it is asked for
/** `+cap:back #222222 #e8323c '404'`: + on, - off, ~ play with it, ! for this moment only; whatever else stands behind it is passed over. Null for
 *  what nobody knows; `own` are the pieces drawn for the song. */
export function readLook(said, own = {}) {
  const m = LOOK.exec(String(said).trim());
  if (!m) return null;
  const [, sign, raw, ways, colors, pattern, text] = m;
  const op = sign || '+';
  const called = raw.toLowerCase();
  const [name, usual] = Object.hasOwn(own, called) ? [called] : SAME[called] ?? [called];
  if (!(name in HAIR) && !(name in PIECES) && !(name in own)) return null;
  const piece = own[name] ?? PIECES[name];
  const known = piece ? (typeof piece.art === 'string' ? {} : piece.art) : HAIR[name].ways;
  const way = ways.toLowerCase().split(/[:/]/).find((w) => Object.hasOwn(known, w)) ?? usual; // of a way there is not, the usual one
  return { op: op === '+' && piece && HELD.has(piece.slot) ? '!' : op, name, way, colors: colors.match(/#[0-9a-f]{6}/gi) ?? [], pattern: PATTERNS[pattern] ? pattern : '', text: text ?? '' };
}

const PLACES = ['drop', 'eyes', 'mouth', 'side', 'front', 'over', 'balloon'];
/** A piece somebody drew for one song: { name, at, box, c, art }. Null when it is not safe, not small or not in the notation. */
export function tailored({ name, at = 'front', art, c = [], play = 'bounce' }) {
  if (typeof art !== 'string' || art.length > 1400 || art.split('|').length > 16 || !/^[a-z][a-z0-9]{1,15}$/.test(name ?? '')) return null;
  const colors = c.filter((x) => COLOR.test(x)).slice(0, 3);
  if (!colors.length) colors.push('#ffffff');
  const place = PLACES.includes(at) ? at : 'front';
  const box = place === 'drop' ? [-100, -110, 100, 110] : [-50, -50, 50, 50];
  return drawn(art, box, colors) && { slot: place === 'drop' ? 'own' : 'prop', at: place, box, c: colors, art, z: 0.85, play };
}

/** The drawing of a piece the way it is worn. */
export const artOf = (piece, way) => (typeof piece.art === 'string' ? piece.art : piece.art[way] ?? Object.values(piece.art)[0]);
export { COLOR, rgb };
