// The way he is on, as a map that follows him: the streets and buildings in 3D (MapLibre, OpenFreeMap through the stage), the route as a
// lit ribbon, the camera behind him looking where he goes, and above it the next turn and when he is there. The gateway guides
// (backend/navigation.py) and speaks the turns; this draws what it is told: `route` (the whole way), `at` (where he is, about once
// a second), `arrived` and `off`. While the phone's camera looks at the road, `scene` (stage/eyes.py) is what it sees: the map comes
// down to the street and stands it all around him (reality.js), as surroundings made of the camera's own picture or as figures, with
// what the camera sees in a corner.

const SOURCE = 'https://tiles.openfreemap.org/';
const FREE_MS = 10000; // after he has moved the map himself, it goes back to following him
const SEEN_MS = 3000; // without a picture for so long, the map alone is shown again
const ARRIVED_MS = 8000;
const NIGHT_SKY = { 'sky-color': '#0b1030', 'horizon-color': '#3b2d6e', 'fog-color': '#0d1124', 'sky-horizon-blend': 0.6, 'horizon-fog-blend': 0.7, 'fog-ground-blend': 0.75 };
// Among his surroundings the eye is low behind him, so that they are seen much as the camera saw them: metres from the eye to him.
const BEHIND_M = { drive: 14, walk: 8 };
const BEHIND_PITCH = 73;
const MAP_FOV = 36.87; // MapLibre's own field of view, from top to bottom
const ACROSS_FOV = 46; // and among his surroundings from side to side, about as a phone's camera: a tall screen sees very little otherwise
const EARTH_M = 40075017;

// Arrows of the turns, in a 24-unit box; the left ones are the right ones mirrored.
const ARROWS = {
  straight: 'M12 21V4M5 11l7-7 7 7',
  right: 'M6 21v-8a3 3 0 0 1 3-3h10M14 5l5 5-5 5',
  'slight-right': 'M8 21v-7l9-9M9 5h8v8',
  'sharp-right': 'M7 21V7a2 2 0 0 1 3.4-1.4L18 13M18 6v7h-7',
  uturn: 'M7 21V9a5 5 0 0 1 10 0v8M12 13l5 5 5-5',
  roundabout: 'M12 21v-6M12 15a5 5 0 1 1 4.3-2.5M19 8l-2.7 4.5-4.5-2.2',
  merge: 'M12 21v-9l-6-8M12 12l6-8',
  arrive: 'M12 22s-7-6.2-7-12a7 7 0 0 1 14 0c0 5.800-7 12-7 12zM12 12.500a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5z',
};

const distance = (m) => (m >= 995 ? `${(m / 1000).toFixed(m < 9950 ? 1 : 0)}km` : `${m < 100 ? Math.max(0, Math.round(m / 10) * 10) : Math.round(m / 50) * 50}m`);
const duration = (s) => {
  const minutes = Math.max(1, Math.round(s / 60));
  return minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} hr ${minutes % 60} min`;
};

function arrow(svg, icon) {
  const left = icon.endsWith('left');
  svg.firstElementChild.setAttribute('d', ARROWS[left ? icon.replace('left', 'right') : icon] ?? ARROWS.straight);
  svg.style.transform = left ? 'scaleX(-1)' : '';
}

let library;
function load() {
  return (library ??= (() => {
    document.head.append(Object.assign(document.createElement('link'), { rel: 'stylesheet', href: 'vendor/maplibre/maplibre-gl.css' }));
    return import('./vendor/maplibre/maplibre-gl.mjs');
  })());
}

const line = (coordinates) => ({ type: 'Feature', properties: {}, geometry: { type: 'LineString', coordinates } });

/** The part of the way behind `along` metres and the part ahead of it, which begins where he is. */
function split(route, lengths, along, here) {
  let i = 1;
  while (i < lengths.length - 1 && lengths[i] < along) i++;
  return [[...route.line.slice(0, i), here], [here, ...route.line.slice(i)]];
}

function metres(route) {
  const lengths = [0];
  for (let i = 1; i < route.line.length; i++) {
    const [ax, ay] = route.line[i - 1], [bx, by] = route.line[i];
    lengths.push(lengths[i - 1] + Math.hypot((bx - ax) * 111195 * Math.cos(ay * Math.PI / 180), (by - ay) * 111195));
  }
  return lengths;
}

export class Way {
  constructor({ send } = {}) {
    const root = document.getElementById('nav');
    const part = (name) => root.querySelector(name);
    Object.assign(this, { root, send, route: null, at: null, map: null, free: 0, gone: 0, eyes: 0, real: false, near: false, flat: false, reality: null,
      turn: part('.n-turn'), turnArrow: part('.n-turn svg'), dist: part('.n-dist'), what: part('.n-what'), then: part('.n-then'),
      trip: part('.n-trip'), eta: part('.n-eta'), left: part('.n-left'), to: part('.n-to'), follow: part('.n-follow'),
      mode: part('.n-mode'), view: part('.n-view'), eye: part('.n-eye'), picture: part('.n-eye img') });
    part('.n-end').addEventListener('click', () => this.send?.({ type: 'support', do: 'nav_stop' }));
    this.mode.addEventListener('click', () => this.send?.({ type: 'support', do: 'nav_mode', value: this.route?.walk ? 'drive' : 'walk' }));
    this.view.addEventListener('click', () => {
      this.flat = !this.flat;
      this.realise(this.eyes > 0 && !this.flat);
    });
    this.follow.addEventListener('click', () => this.recentre());
  }

  get shown() {
    return !this.root.hidden;
  }

  take({ route, at, scene, arrived, off }) {
    if (route) this.begin(route);
    if (at && this.route) this.move(at);
    if (scene && this.route) this.see(scene);
    if (arrived && this.route) this.arrive(arrived);
    if (off) this.close();
  }

  begin(route) {
    clearTimeout(this.gone);
    const fresh = !this.route;
    this.route = route;
    this.lengths = metres(route);
    this.at = null;
    this.root.hidden = false;
    document.body.classList.add('navigating');
    this.root.classList.remove('arrived');
    this.to.textContent = route.to.name;
    this.mode.textContent = route.walk ? 'Drive' : 'Walk';
    this.hud({ step: 0, to_step: route.steps[0]?.at ?? route.length, left_m: route.length, left_s: route.seconds });
    this.open(fresh);
  }

  async open(fresh) {
    const [maplibre, { Reality }] = await Promise.all([load(), import('./reality.js')]);
    const { Map, Marker } = maplibre;
    const route = this.route;
    if (!route) return; // ended while the library came
    if (!this.map) {
      this.map = new Map({
        container: this.root.querySelector('.n-map'),
        style: `${location.origin}/ofm/styles/dark`,
        transformRequest: (url) => ({ url: url.replace(SOURCE, `${location.origin}/ofm/`) }),
        center: route.line[0], zoom: 16, pitch: 55, maxPitch: 85, maxZoom: 24, attributionControl: false, pixelRatio: Math.min(devicePixelRatio, 2),
      });
      for (const event of ['dragstart', 'rotatestart', 'zoomstart', 'pitchstart']) this.map.on(event, (e) => e.originalEvent && this.hold());
      this.reality = new Reality(maplibre, NIGHT_SKY);
      this.map.once('style.load', () => this.dress());
      const puck = document.createElement('div');
      puck.className = 'n-puck';
      puck.innerHTML = '<svg viewBox="0 0 48 48" aria-hidden="true"><circle cx="24" cy="24" r="22"/><path d="M24 9l12 28-12-7-12 7z"/></svg>';
      this.puck = new Marker({ element: puck, rotationAlignment: 'map', pitchAlignment: 'map' }).setLngLat(route.line[0]).addTo(this.map);
      const pin = document.createElement('div');
      pin.className = 'n-pin';
      pin.append(document.createElement('b'), document.createElement('i'));
      this.pin = new Marker({ element: pin, anchor: 'bottom' }).setLngLat(route.line.at(-1)).addTo(this.map);
    }
    this.pin.getElement().firstChild.textContent = route.to.name;
    this.pin.setLngLat(route.line.at(-1));
    this.draw();
    if (this.at) {
      this.puck.setLngLat([this.at.lon, this.at.lat]).setRotation(this.at.heading);
      return this.look(1800);
    }
    if (!fresh) return;
    // Before the phone has said where it is: the whole way, from above.
    const xs = route.line.map((p) => p[0]), ys = route.line.map((p) => p[1]);
    this.map.fitBounds([[Math.min(...xs), Math.min(...ys)], [Math.max(...xs), Math.max(...ys)]], { padding: this.padding(true), pitch: 40, maxZoom: 16.5, duration: 1200 });
  }

  /** The night streets with buildings that stand, names in Korean, and the way. */
  dress() {
    const map = this.map;
    const layers = map.getStyle().layers;
    const names = layers.find((l) => l.type === 'symbol')?.id;
    // Among his surroundings the map is the ground alone: its buildings would stand before them, and names and streets would cross them.
    this.covered = () => map.getStyle().layers.filter((l) => l.type !== 'background' && l.type !== 'custom' && l.layout?.visibility !== 'none').map((l) => l.id);
    for (const l of layers) {
      if (l.type === 'symbol' && JSON.stringify(l.layout?.['text-field'] ?? '').includes('name')) map.setLayoutProperty(l.id, 'text-field', ['coalesce', ['get', 'name:ko'], ['get', 'name']]);
    }
    if (map.getLayer('building')) map.removeLayer('building');
    map.addLayer({ id: 'n-buildings', type: 'fill-extrusion', source: 'openmaptiles', 'source-layer': 'building', minzoom: 14, paint: {
      'fill-extrusion-color': ['interpolate', ['linear'], ['coalesce', ['get', 'render_height'], 8], 0, '#1b2138', 40, '#2c3560', 150, '#4a4f8f'],
      'fill-extrusion-height': ['coalesce', ['get', 'render_height'], 8],
      'fill-extrusion-base': ['coalesce', ['get', 'render_min_height'], 0],
      'fill-extrusion-opacity': 0.82,
      'fill-extrusion-vertical-gradient': true,
    } }, names);
    const width = (at16) => ['interpolate', ['exponential', 1.5], ['zoom'], 11, at16 / 3, 16, at16, 19, at16 * 2.4];
    const empty = line([]);
    map.addSource('n-done', { type: 'geojson', data: empty });
    map.addSource('n-ahead', { type: 'geojson', data: empty });
    map.addSource('n-next', { type: 'geojson', data: { type: 'FeatureCollection', features: [] } });
    const round = { 'line-cap': 'round', 'line-join': 'round' };
    map.addLayer({ id: 'n-done', type: 'line', source: 'n-done', layout: round, paint: { 'line-color': '#59607a', 'line-width': width(10), 'line-opacity': 0.8 } }, names);
    map.addLayer({ id: 'n-glow', type: 'line', source: 'n-ahead', layout: round, paint: { 'line-color': '#27b3ff', 'line-width': width(34), 'line-blur': width(16), 'line-opacity': 0.55 } }, names);
    map.addLayer({ id: 'n-ahead', type: 'line', source: 'n-ahead', layout: round, paint: { 'line-color': '#4fd2ff', 'line-width': width(15) } }, names);
    map.addLayer({ id: 'n-next', type: 'circle', source: 'n-next', paint: { 'circle-radius': 9, 'circle-color': '#fff', 'circle-stroke-color': '#1496ff', 'circle-stroke-width': 4, 'circle-pitch-alignment': 'map' } }, names);
    map.setSky(NIGHT_SKY);
    map.addLayer(this.reality.layer);
    this.dressed = true;
    this.draw();
    if (this.at) this.reality.self(this.at, this.route.walk);
    const real = this.real; // the camera may have looked before the map was there
    this.real = false;
    this.realise(real);
  }

  draw() {
    if (!this.dressed || !this.route) return;
    const route = this.route, at = this.at;
    const [done, ahead] = at ? split(route, this.lengths, at.along, [at.lon, at.lat]) : [[], route.line];
    this.map.getSource('n-done').setData(line(done));
    this.map.getSource('n-ahead').setData(line(ahead));
    this.reality.path(ahead);
    const step = route.steps[at?.step ?? 0];
    this.map.getSource('n-next').setData({ type: 'FeatureCollection',
      features: step && step.icon !== 'arrive' ? [{ type: 'Feature', properties: {}, geometry: { type: 'Point', coordinates: step.point } }] : [] });
  }

  move(at) {
    const first = !this.at;
    this.at = at;
    this.hud(at);
    if (!this.map) return;
    this.puck.setLngLat([at.lon, at.lat]).setRotation(at.heading);
    this.reality?.self(at, this.route.walk);
    this.draw();
    if (!this.free) this.look(first ? 2200 : 1000);
  }

  /** A picture of the camera: what it sees stands around him, and the picture in the corner. Or his surroundings, made of one in 3D. */
  see({ objects, lanes, thumb, away, surface }) {
    if (away && this.reality?.surrounded()) return void (this.eye.hidden = true); // the surroundings stand without the figures' eyes
    clearTimeout(this.eyes);
    if (away) return this.blind();
    this.eyes = setTimeout(() => this.blind(), SEEN_MS);
    this.view.hidden = false;
    if (surface) {
      if (!this.flat) this.reality?.surface(surface); // on the map from above nothing of it would be seen
    } else {
      if (thumb) this.picture.src = `data:image/jpeg;base64,${thumb}`;
      this.eye.hidden = !thumb;
      this.reality?.see({ objects, lanes });
    }
    if (!this.flat) this.realise(true);
  }

  blind() {
    this.eyes = 0;
    this.eye.hidden = this.view.hidden = true;
    this.reality?.forget();
    this.realise(false);
  }

  /** Down to the street with all that the camera sees, or back up to the map. */
  realise(on) {
    const near = on && !!this.reality?.surrounded();
    const changed = on !== this.real || near !== this.near;
    this.real = on;
    this.near = near;
    this.view.textContent = this.flat ? 'Reality' : 'Map';
    this.root.classList.toggle('real', on);
    if (!this.dressed || !changed) return;
    this.reality.show(on);
    this.puck.getElement().hidden = on;
    if (near) this.under ??= this.covered();
    for (const id of this.under ?? []) this.map.setLayoutProperty(id, 'visibility', near ? 'none' : 'visible');
    if (!near) this.under = null;
    this.map.setPaintProperty('n-buildings', 'fill-extrusion-opacity', on ? 0.45 : 0.82);
    this.map.setPaintProperty('n-ahead', 'line-opacity', on ? 0.6 : 1);
    if (this.at && !this.free) this.look(900);
  }

  /** What the panels cover, the map keeps free. Following, he is shown low, with the way ahead of him above. */
  padding(overview = false) {
    const { clientWidth: w, clientHeight: h } = this.root;
    const wide = w > h, side = wide ? this.trip.offsetWidth + 24 : 0;
    const above = wide ? 0 : this.turn.offsetTop + this.turn.offsetHeight;
    const below = wide ? 0 : h - this.trip.offsetTop;
    return overview ? { top: above + 50, bottom: below + 30, left: side + 40, right: 40 } : { top: Math.round(h * 0.4), bottom: below, left: side, right: 0 };
  }

  look(ms) {
    const at = this.at;
    const near = at.to_step < 150, far = at.to_step > 900;
    // In the reality view the camera hangs a few car lengths behind him, so that what stands around him is seen in its size.
    let zoom = this.real ? (this.route.walk ? 21.4 : 20.9) : this.route.walk ? (near ? 18.6 : 18) : near ? 17.8 : far ? 16.3 : 17.1;
    let pitch = this.real ? 72 : this.route.walk ? 55 : 63;
    // A fold changes the shape of the screen: the field of view follows it.
    const { clientWidth, clientHeight } = this.root;
    const tall = (2 * Math.atan((Math.tan((ACROSS_FOV * Math.PI) / 360) * clientHeight) / clientWidth) * 180) / Math.PI;
    const fov = this.near ? Math.min(75, Math.max(MAP_FOV, tall)) : MAP_FOV;
    if (Math.abs(this.map.getVerticalFieldOfView() - fov) > 0.5) this.map.setVerticalFieldOfView(fov);
    if (this.near) {
      const behind = BEHIND_M[this.route.walk ? 'walk' : 'drive'];
      // How far the map's eye stands from what it looks at, in points of the screen; a zoom says how many metres a point is.
      const points = (0.5 * clientHeight) / Math.tan((fov * Math.PI) / 360);
      zoom = Math.log2((EARTH_M * Math.cos((at.lat * Math.PI) / 180) * points) / (512 * behind));
      pitch = BEHIND_PITCH;
    }
    this.map.easeTo({ center: [at.lon, at.lat], bearing: at.heading, pitch, zoom, padding: this.padding(), duration: ms, easing: (t) => t, essential: true });
  }

  hold() {
    clearTimeout(this.free);
    this.free = setTimeout(() => this.recentre(), FREE_MS);
    this.follow.hidden = false;
  }

  recentre() {
    clearTimeout(this.free);
    this.free = 0;
    this.follow.hidden = true;
    if (this.at && this.map) this.look(700);
  }

  hud({ step, to_step, left_m, left_s }) {
    const steps = this.route.steps, next = steps[step];
    const there = !next || next.icon === 'arrive';
    arrow(this.turnArrow, next?.icon ?? 'straight');
    this.dist.textContent = distance(to_step);
    this.what.textContent = there ? `Destination: ${this.route.to.name}` : [next.label, next.road].filter(Boolean).join(' · ');
    const after = !there && steps[step + 1];
    const soon = after && after.icon !== 'arrive' && after.at - next.at < 200;
    this.then.hidden = !soon;
    if (soon) this.then.textContent = `Then ${after.label}`;
    this.eta.textContent = `Arrive at ${new Date(Date.now() + left_s * 1000).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit' })}`;
    this.left.textContent = `${duration(left_s)} · ${distance(left_m)}`;
  }

  arrive({ name }) {
    this.root.classList.add('arrived');
    arrow(this.turnArrow, 'arrive');
    this.dist.textContent = 'Arrived';
    this.what.textContent = name;
    this.then.hidden = true;
    clearTimeout(this.eyes);
    this.blind();
    this.recentre();
    this.map?.easeTo({ center: this.route.line.at(-1), zoom: 17.8, pitch: 50, bearing: (this.map.getBearing() + 60) % 360, padding: this.padding(), duration: ARRIVED_MS - 1000 });
    this.gone = setTimeout(() => this.close(), ARRIVED_MS);
  }

  close() {
    clearTimeout(this.gone);
    clearTimeout(this.free);
    clearTimeout(this.eyes);
    this.free = this.eyes = 0;
    this.follow.hidden = this.eye.hidden = this.view.hidden = true;
    this.real = this.near = this.flat = false;
    this.root.classList.remove('real');
    this.reality?.dispose();
    this.reality = null;
    this.route = this.at = null;
    this.root.hidden = true;
    document.body.classList.remove('navigating');
    this.map?.remove(); // its drawing surface and workers are given back
    this.map = null;
    this.dressed = false;
    this.under = null;
  }
}
