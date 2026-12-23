// Words that can be read whatever passes behind them. The stream chooses ink and world, but worlds move, replace each other
// and shine through; so the ground behind the words is painted once more, small and without the words, and looked at. Where
// ink and ground come too close, the letters get a soft halo out of the scene's own dark or light, and lose it again after.

const SCALE = 0.25;
const NS = 'http://www.w3.org/2000/svg';
const POSE = ['opacity', 'visibility', 'transform', 'translate', 'scale', 'rotate', 'fill', 'stroke', 'fill-opacity', 'stroke-opacity', 'stroke-dashoffset', 'background-color', 'background-position', 'clip-path', 'filter'];
const pad = Object.assign(document.createElement('canvas'), { width: 1, height: 1 }).getContext('2d', { willReadFrequently: true });
const small = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
const thumbs = new WeakMap();
const colours = new Map();
const halos = new WeakMap(); // element: { ink, own }

const LINEAR = Float32Array.from({ length: 256 }, (_, i) => (i / 255 <= 0.04045 ? i / 255 / 12.92 : ((i / 255 + 0.055) / 1.055) ** 2.4));
const light = (r, g, b) => 0.2126 * LINEAR[r] + 0.7152 * LINEAR[g] + 0.0722 * LINEAR[b];
const ratio = (a, b) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);

/** Red, green, blue and alpha of any computed colour; null for a gradient or none. */
function rgba(css) {
  if (!/^(#|rgb|hsl|okl|lab|lch|color)/.test(css)) return null;
  if (!colours.has(css)) {
    if (colours.size > 300) colours.clear();
    pad.clearRect(0, 0, 1, 1);
    pad.fillStyle = css;
    pad.fillRect(0, 0, 1, 1);
    colours.set(css, [...pad.getImageData(0, 0, 1, 1).data]);
  }
  return colours.get(css);
}

function thumb(img) {
  if (!img.naturalWidth) return '';
  if (!thumbs.has(img)) {
    const c = document.createElement('canvas');
    c.width = 160;
    c.height = Math.max(1, Math.round((160 * img.naturalHeight) / img.naturalWidth));
    c.getContext('2d').drawImage(img, 0, 0, c.width, c.height);
    thumbs.set(img, c.toDataURL('image/webp', 0.7));
  }
  return thumbs.get(img);
}

/** A still copy in the pose of this moment. */
function still(root) {
  const copy = root.cloneNode(true);
  const [from, to] = [[root, ...root.querySelectorAll('*')], [copy, ...copy.querySelectorAll('*')]];
  const moving = new Set(root.getAnimations({ subtree: true }).filter((a) => !a.effect?.pseudoElement).map((a) => a.effect?.target));
  from.forEach((el, i) => {
    if (moving.has(el)) {
      const cs = getComputedStyle(el);
      for (const p of POSE) to[i].style.setProperty(p, cs.getPropertyValue(p), 'important');
    }
    if (el.localName === 'img') to[i].setAttribute('src', thumb(el));
  });
  for (const v of copy.querySelectorAll('video, iframe, canvas')) v.remove();
  return copy;
}

const pageCss = [...document.querySelectorAll('head style')].map((s) => s.textContent).join('\n');
/** What is behind the words right now, as pixels at SCALE. */
async function paint(stage, W, H) {
  const world = document.createElement('div');
  world.id = 'stage';
  const cs = getComputedStyle(stage);
  world.style.cssText = `position:absolute;inset:0;width:${W}px;height:${H}px;color:${cs.color};${['--c1', '--c2', '--c3', '--c4', '--c5', '--ink', '--ground'].map((n) => `${n}:${cs.getPropertyValue(n)}`).join(';')}`;
  world.append(still(stage.querySelector('#sky')));
  for (const layer of stage.querySelectorAll('.layer')) {
    const l = layer.cloneNode(false);
    for (const c of layer.children) l.append(still(c));
    world.append(l);
  }
  const css = `${pageCss}\n${document.adoptedStyleSheets.map((s) => [...s.cssRules].map((r) => r.cssText).join('\n')).join('\n')}
    * { animation: none !important; transition: none !important; }
    .cue * { -webkit-text-fill-color: transparent !important; text-shadow: none !important; text-decoration-color: transparent !important; }
    .cue svg text { opacity: 0 !important; }`;
  const svg = document.createElementNS(NS, 'svg');
  svg.setAttribute('width', W * SCALE);
  svg.setAttribute('height', H * SCALE);
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  const page = document.createElementNS(NS, 'foreignObject');
  page.setAttribute('width', W);
  page.setAttribute('height', H);
  page.append(Object.assign(document.createElement('style'), { textContent: css }), world);
  svg.append(page);
  const img = new Image();
  img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(new XMLSerializer().serializeToString(svg))}`;
  await img.decode();
  const { canvas } = small;
  canvas.width = Math.round(W * SCALE);
  canvas.height = Math.round(H * SCALE);
  small.drawImage(img, 0, 0);
  return small.getImageData(0, 0, canvas.width, canvas.height);
}

/** How well ink stands out from what is behind a word: the contrast its worse parts have, the mean colour there, and the
 *  light of the parts it stands out from best. */
function look(px, r, ink) {
  const [x0, x1] = [Math.max(0, Math.floor(r.left * SCALE)), Math.min(px.width, Math.ceil(r.right * SCALE))];
  const [y0, y1] = [Math.max(0, Math.floor(r.top * SCALE)), Math.min(px.height, Math.ceil(r.bottom * SCALE))];
  const all = [];
  const lights = [];
  const mean = [0, 0, 0];
  for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) {
    const i = (y * px.width + x) * 4;
    lights.push(light(px.data[i], px.data[i + 1], px.data[i + 2]));
    all.push(ratio(ink, lights.at(-1)));
    for (let k = 0; k < 3; k++) mean[k] += px.data[i + k];
  }
  if (!all.length) return null;
  all.sort((a, b) => a - b);
  lights.sort((a, b) => a - b);
  const at = (p) => lights[Math.floor((lights.length - 1) * p)];
  return { low: all[Math.floor(all.length * 0.15)], dark: at(0.1), bright: at(0.9), mean: mean.map((v) => v / all.length) };
}

/** The ground's own colour, as much darker or lighter as the ink needs, and never a glow on the parts that are fine. */
function shade({ mean, ...parts }, ink, need) {
  const own = light(...mean.map(Math.round));
  const dark = Math.min(parts.dark, (ink + 0.05) / (need * 1.6) - 0.05);
  const bright = Math.max(parts.bright, (ink + 0.05) * need * 1.6 - 0.05);
  if (ratio(ink, 0) > ratio(ink, 1)) {
    const k = Math.min(1, Math.max(0, dark) / Math.max(own, 1e-4)) ** (1 / 2.2);
    return mean.map((v) => Math.round(v * k));
  }
  const k = Math.min(1, Math.max(0, (Math.min(1, bright) - own) / (1 - own || 1))) ** (1 / 2.2);
  return mean.map((v) => Math.round(v + (255 - v) * k));
}

const pieces = (text, end) => text.match(new RegExp(`(?:[^(${end}]|\\((?:[^()]|\\((?:[^()]|\\([^()]*\\))*\\))*\\))+`, 'g')) ?? []; // a list or a value, whole brackets together
const AROUND = Array.from({ length: 16 }, (_, i) => [Math.cos((i * Math.PI) / 4 + (i > 7 ? 0.39 : 0)), Math.sin((i * Math.PI) / 4 + (i > 7 ? 0.39 : 0))].map((v) => (v * (i > 7 ? 0.5 : 0.23)).toFixed(3)).concat(i > 7 ? 18 : 40));
/** Text shadows without a blur. Whenever a word is painted, every blur takes the graphics card some five surfaces of its own, and a hard shadow
 *  none; so the letters stand around themselves in two faint rings instead. */
export const hard = (shadows) => pieces(shadows, ',').map((one) => {
  const [lengths, colour] = [[], []];
  for (const part of pieces(one, '\\s')) (/^([-+.\d]|calc)/.test(part) ? lengths : colour).push(part === '0' ? '0px' : part);
  const [x, y, blur] = lengths;
  if (!blur || parseFloat(blur) === 0) return one;
  return AROUND.map(([dx, dy, k]) => `calc(${x} + ${blur} * ${dx}) calc(${y} + ${blur} * ${dy}) 0 color-mix(in srgb, ${colour.join(' ') || 'currentcolor'} ${k}%, transparent)`).join(', ');
}).join(', ');

/** `now`: at once. `song`: in a form that costs nothing; the soft light behind a line is its shade (performance.py). */
function wear(el, ink, now = false, song = false) {
  const drawn = el instanceof SVGElement;
  if (drawn && song) { // text in a drawing knows no shadow, and a filter is a surface: one faint edge under the letters
    if (getComputedStyle(el).stroke === 'none') Object.assign(el.style, { stroke: `rgb(${ink.join(' ')} / .5)`, strokeWidth: '.14em', strokeLinejoin: 'round', paintOrder: 'stroke' });
    return;
  }
  const prop = drawn ? 'filter' : 'textShadow';
  const cs = getComputedStyle(el);
  const was = cs[prop];
  const own = halos.get(el)?.own ?? { css: was, inline: el.style[prop] };
  const c = ink && `rgb(${ink.join(' ')})`;
  el.style[prop] = !c ? own.inline
    : song ? `${hard(`0 0 .13em ${c}`)}${own.css === 'none' ? '' : `, ${own.css}`}`
    : drawn ? `drop-shadow(0 0 .07em ${c}) drop-shadow(0 0 .16em ${c}) drop-shadow(0 0 .3em ${c})`
      : `0 0 .06em ${c}, 0 0 .14em ${c}, 0 0 .3em ${c}, 0 0 .3em ${c}, 0 0 .7em ${c}${own.css === 'none' ? '' : `, ${own.css}`}`;
  if (ink) halos.set(el, { ink, own, song });
  else halos.delete(el);
  if (!now) el.animate([{ [prop]: was }, {}], { duration: 400, easing: 'ease-in-out' });
}

/** Nothing of it can be seen yet, so it may change at once. */
function unseen(el) {
  let o = 1;
  for (let e = el; e && o > 0.06; e = e.parentElement) o *= getComputedStyle(e).opacity;
  return o <= 0.06;
}

const bearer = (el) => (el instanceof SVGElement ? el : el.parentElement);
/** The shadow a word was written with, without what was lent to it. */
export const ownShadow = (el, cs) => halos.get(bearer(el))?.own.css ?? cs.textShadow;
/** The same word in the next moment keeps the ground it stood on. */
export function pass(from, to) {
  const h = halos.get(bearer(from));
  if (h && !halos.has(bearer(to)) && from instanceof SVGElement === to instanceof SVGElement) wear(bearer(to), h.ink, true, h.song);
}

/** The words of a song get the scene's own dark or light around them before they are seen, without looking: a look costs a
 *  phone several frames, and in a song something is always just arriving. */
export function dress(words, ground) {
  const g = rgba(ground);
  if (!g) return;
  for (const el of new Set(words.filter((w) => w.isConnected).map(bearer))) {
    const cs = getComputedStyle(el);
    if (halos.has(el) || cs.webkitBackgroundClip.includes('text')) continue;
    const ink = rgba(el instanceof SVGElement ? cs.fill : cs.color);
    if (ink && ratio(light(...ink.slice(0, 3)), light(...g.slice(0, 3))) >= 3) wear(el, g.slice(0, 3), true, true);
  }
}

/** `words` are elements that hold words, each standing for itself; `fresh` tells those that are only just arriving. */
export async function mindGround(stage, words, W, H, fresh) {
  const px = await paint(stage, W, H);
  const groups = new Map();
  for (const w of words) {
    if (!w.isConnected) continue;
    const el = bearer(w);
    if (!groups.has(el)) {
      const cs = getComputedStyle(el);
      const drawn = el instanceof SVGElement;
      const ink = cs.webkitBackgroundClip.includes('text') || (drawn && cs.filter !== 'none' && !halos.has(el)) ? null : rgba(drawn ? cs.fill : getComputedStyle(w).color);
      groups.set(el, { ink: ink && ink[3] > 100 ? light(...ink) : null, size: parseFloat(cs.fontSize), drawn, worst: null, fresh: fresh?.has(w) });
    }
    const g = groups.get(el);
    if (g.ink == null) continue;
    const r = w.getBoundingClientRect();
    if (g.drawn) g.scale ??= Math.sqrt(Math.abs(((m) => m.a * m.d - m.b * m.c)(w.getScreenCTM())));
    const seen = look(px, r, g.ink);
    if (seen && (!g.worst || seen.low < g.worst.low)) g.worst = seen;
  }
  for (const [el, g] of groups) {
    if (!g.worst) continue;
    const need = g.size * (g.scale ?? 1) >= 24 ? 3 : 4.5;
    const has = halos.get(el);
    if (g.worst.low < need) {
      const ink = shade(g.worst, g.ink, need);
      if (!has || ratio(light(...has.ink), g.ink) < need) wear(el, ink, g.fresh && unseen(el));
    } else if (has && g.worst.low > need * 1.35) wear(el, null);
  }
}
