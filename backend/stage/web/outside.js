const density = { rain: 90, shower: 195, thunder: 150, snow: 125, blizzard: 240, squall: 225 };
const rand = Math.random;

// The page clock stops with the screen. Expiry and local sunrise/sunset use wall time instead.
export class Outside {
  constructor(canvas, light) {
    this.canvas = canvas;
    this.light = light;
    this.reduce = matchMedia('(prefers-reduced-motion: reduce)');
    this.drops = [];
    this.spray = [];
    this.elapsed = this.time = 0;
    this.update({});
  }

  update({ effect = '', wind = 0, rise, set, ttl = 600 }) {
    if (this.effect !== effect) {
      this.drops.length = this.spray.length = 0;
      if (!this.snow || (effect !== 'snow' && effect !== 'blizzard')) this.drift = null;
      this.nextFlash = this.time + 2 + rand() * 5;
      this.flash = 0;
    }
    this.effect = effect;
    this.snow = effect === 'snow' || effect === 'blizzard';
    this.wind = Math.min(30, wind);
    this.rise = rise;
    this.set = set;
    this.until = effect ? Date.now() + ttl * 1000 : 0;
    this.sunAt = 0;
    if (!density[effect] || this.reduce.matches) this.canvas.hidden = true;
    if (!effect) this.light.removeAttribute('data-sun');
  }

  frame(dt, idle, song) {
    if (!this.until) return;
    const now = Date.now();
    if (now >= this.until) return this.update({});
    if (idle !== this.idle || now >= this.sunAt) {
      this.idle = idle;
      this.sunAt = now + 15000;
      if (idle && this.rise && this.set) {
        const t = now / 1000;
        this.light.dataset.sun = Math.abs(t - this.rise) <= 1800 ? 'dawn' : Math.abs(t - this.set) <= 1800 ? 'dusk' : t > this.rise && t < this.set ? 'day' : 'night';
      } else this.light.removeAttribute('data-sun');
    }
    const count = density[this.effect];
    if (!count) return;
    if (this.reduce.matches) {
      if (!this.canvas.hidden) this.canvas.hidden = true;
      return;
    }
    this.elapsed += dt;
    if (this.elapsed < (song ? 1 / 24 : 1 / 30)) return;
    const step = Math.min(this.elapsed, 0.06);
    this.elapsed = 0;
    this.time += step;
    const canvas = this.canvas, w = innerWidth, h = innerHeight;
    const c = this.ctx ??= canvas.getContext('2d');
    if (w !== this.w || h !== this.h) {
      const dpr = Math.min(devicePixelRatio, 1.5, Math.sqrt(850000 / (w * h)));
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
      c.setTransform(dpr, 0, 0, dpr, 0, 0);
      this.w = w;
      this.h = h;
      this.drops.length = this.spray.length = 0;
      this.drift = null;
    }
    if (canvas.hidden) canvas.hidden = false;
    if (this.song !== song) {
      canvas.classList.toggle('during-song', song);
      this.song = song;
    }
    c.clearRect(0, 0, w, h);
    const storm = this.effect === 'squall' || this.effect === 'blizzard';
    const t = this.time;
    const gust = storm ? 305 + 155 * Math.sin(t * 1.7) + 80 * Math.cos(t * 3.3) : 5 * this.wind;
    const n = Math.round(count * Math.min(1.5, w * h / 345000) * (song ? 0.42 : 1));
    const drops = this.drops;
    if (drops.length > n) drops.length = n;
    while (drops.length < n) {
      const p = {};
      this.spawn(p);
      p.y = rand() * p.floor;
      drops.push(p);
    }
    if (this.snow && !this.drift) {
      this.drift = new Float32Array(Math.ceil(w / 7) + 1);
      this.capacity = Float32Array.from(this.drift, (_, i) => 31 + 7 * Math.cos(i * 0.4 + t) + rand() * 10);
    }
    if (this.effect === 'thunder' && !song) this.lightning(c, step);
    c.lineCap = 'round';
    c.strokeStyle = '#b6deff';
    c.fillStyle = '#f6fdff';
    for (const p of drops) {
      const vx = (gust + (this.snow ? 24 * Math.sin(p.phase + 2 * t) : 0) + (storm ? 115 * Math.sin(0.018 * p.y + t * 4) : 0)) * p.depth;
      const vy = p.v + (storm ? 60 * Math.cos(p.x / 102 + t * 4) : 0);
      p.x = (p.x + vx * step + w) % w;
      p.y += vy * step;
      c.globalAlpha = (this.snow ? 0.83 : 0.46) * p.depth;
      if (this.snow) {
        const k = Math.floor(p.x / 7);
        if (p.y >= h - this.drift[k]) {
          const bank = this.drift;
          const near = (bank[k - 1] ?? bank[k]) + (bank[k + 1] ?? bank[k]);
          const limit = this.capacity[k];
          bank[k] = Math.min(limit, 0.82 * bank[k] + 0.09 * near + (1.4 + rand() * 3) * (1 - bank[k] / limit));
          this.spawn(p);
        } else {
          c.beginPath();
          c.arc(p.x, p.y, p.depth * 2.7, 0, 2 * Math.PI);
          c.fill();
        }
      } else if (p.y >= p.floor) {
        this.impact(p, vx);
        this.spawn(p);
      } else {
        c.lineWidth = 1.3 * p.depth;
        c.beginPath();
        c.moveTo(p.x, p.y);
        c.lineTo(p.x - vx * 0.023, p.y - vy * 0.023);
        c.stroke();
      }
    }
    if (this.snow) {
      c.globalAlpha = 0.84;
      c.beginPath();
      c.moveTo(0, h);
      for (let i = 0; i < this.drift.length - 1; i++) c.lineTo(7 * i, h - this.drift[i]);
      c.lineTo(w, h - this.drift.at(-2));
      c.lineTo(w, h);
      c.fill();
    } else this.splash(c, step);
    c.globalAlpha = 1;
  }

  spawn(p) {
    p.depth = 0.35 + rand() * 0.65;
    p.x = rand() * this.w;
    p.y = -rand() * 32;
    p.phase = rand() * Math.PI * 2;
    p.floor = this.snow ? this.h : this.h * (0.76 + p.depth * 0.22);
    p.v = (this.snow ? 42 + 58 * p.depth : 390 + 560 * p.depth) * (0.85 + rand() * 0.3);
  }

  impact(p, wind) {
    const spray = this.spray, many = this.effect === 'rain' ? 2 : 4;
    for (let i = 0; i < many && spray.length < 144; i++) {
      const q = this.pool?.pop() ?? {};
      q.x = p.x;
      q.y = q.floor = p.floor;
      q.vx = wind * 0.16 + (i % 2 ? 1 : -1) * (18 + rand() * 46);
      q.vy = -p.v * (0.05 + rand() * 0.1);
      spray.push(q);
    }
  }

  splash(c, dt) {
    const spray = this.spray;
    c.globalAlpha = 0.58;
    c.beginPath();
    for (let i = spray.length - 1; i >= 0; i--) {
      const q = spray[i];
      q.x += q.vx * dt;
      q.y += dt * (q.vy + 300 * dt);
      q.vy += 600 * dt;
      if (q.y >= q.floor) {
        spray[i] = spray[spray.length - 1];
        spray.pop();
        (this.pool ??= []).push(q);
      } else {
        c.moveTo(q.x + 1.1, q.y);
        c.arc(q.x, q.y, 1.1, 0, Math.PI * 2);
      }
    }
    c.fill();
  }

  lightning(c, dt) {
    if (this.time >= this.nextFlash) {
      this.nextFlash = this.time + 9 + 11 * rand();
      this.flash = 1;
      this.cloud = this.w * (rand() < 0.5 ? 0.15 : 0.85);
    }
    if (this.flash <= 0) return;
    this.flash -= dt * 1.5;
    c.globalAlpha = Math.max(0, this.flash) * 0.26;
    const glow = c.createRadialGradient(this.cloud, 0, 0, this.cloud, 0, this.h * 0.58);
    glow.addColorStop(0, '#efebff');
    glow.addColorStop(1, 'transparent');
    c.fillStyle = glow;
    c.fillRect(0, 0, this.w, this.h * 0.6);
    c.strokeStyle = '#ffffff';
    c.lineWidth = 2;
    c.beginPath();
    c.moveTo(this.cloud, 0);
    c.lineTo(this.cloud - 35, this.h * 0.17);
    c.lineTo(this.cloud - 12, this.h * 0.16);
    c.lineTo(this.cloud - 56, this.h * 0.31);
    c.stroke();
  }
}
