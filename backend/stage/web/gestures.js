// A gesture owns one view until its last contact lifts. A pinch never counts as two taps.
const limit = (x, low, high) => Math.min(high, Math.max(low, x));

export class Gestures {
  contacts = new Map();
  tap = null;

  down(view, e) {
    if (this.contacts.size >= 2) return false;
    const first = this.contacts.values().next().value;
    if (first && first.view !== view) return false;
    const { clientX: x, clientY: y } = e;
    this.contacts.set(e.pointerId, { view, x, y, originX: x, originY: y, since: e.timeStamp, moved: !!first });
    if (first) {
      first.moved = true;
      this.tap = null;
    }
    view.held = view.keep = true;
    view.tour = 1;
    view.dance = 0;
    view.v = {};
    return true;
  }

  move(e) {
    const t = this.contacts.get(e.pointerId);
    if (!t) return false;
    const { view: v } = t;
    const dx = e.clientX - t.x;
    const dy = e.clientY - t.y;
    if (Math.hypot(e.clientX - t.originX, e.clientY - t.originY) >= 12) t.moved = true;
    if (this.contacts.size === 2) {
      const [a, b] = this.contacts.values();
      const other = a === t ? b : a;
      const distance = (x, y) => Math.max(12, Math.hypot(x - other.x, y - other.y));
      const zoom = limit(v.zoom * distance(e.clientX, e.clientY) / distance(t.x, t.y), 0.5, 5);
      const shift = 1 - zoom / v.zoom;
      v.panX += ((t.x + other.x) / 2 - v.at.x - v.panX) * shift + dx / 2;
      v.panY += ((t.y + other.y) / 2 - v.at.y - v.panY) * shift + dy / 2;
      const radius = v.at.s * zoom;
      v.panX = limit(v.panX, -radius, radius);
      v.panY = limit(v.panY, -radius, radius);
      v.zoom = zoom;
    } else {
      const per = 1 / Math.max(24, v.at.s * v.zoom * 0.72);
      v.yaw += dx * per;
      v.pitch += dy * per;
    }
    t.x = e.clientX;
    t.y = e.clientY;
    return true;
  }

  up(e) {
    const t = this.contacts.get(e.pointerId);
    if (!t) return false;
    this.contacts.delete(e.pointerId);
    t.view.held = this.contacts.size > 0;
    const tap = e.type === 'pointerup' && !t.moved && e.timeStamp - t.since < 260;
    if (tap && this.tap?.view === t.view && e.timeStamp - this.tap.at < 340 && Math.hypot(t.x - this.tap.x, t.y - this.tap.y) < 36) {
      t.view.reset();
      this.tap = null;
    } else this.tap = tap ? { view: t.view, at: e.timeStamp, x: t.x, y: t.y } : null;
    return true;
  }

  forget(view) {
    if (this.tap?.view === view) this.tap = null;
    for (const [pointer, contact] of this.contacts) if (contact.view === view) this.contacts.delete(pointer);
    view.held = false;
  }

  clear() {
    this.tap = null;
    for (const { view } of this.contacts.values()) view.held = false;
    this.contacts.clear();
  }
}
