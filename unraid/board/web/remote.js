'use strict';
/* The picture of a seat on the phone, and the phone as its touchpad and keyboard. Loaded last, so it also starts the page. */

// ------------------------------------------------------------------ live picture
const big = $('.big');
const Live = {
  /* "seat/window" -> its last picture. A window that is behind another one shows what was last seen of it. */
  pics: new Map(), busy: false,
  wanted() { const s = seat(); return !document.hidden && U.link === 'on' && on(s) && (big.open || (page() === 'seats' && view() !== 'games')) ? s : null; },
  want() { if (!this.busy && this.wanted()) this.look(); },
  async look() {
    const s = this.wanted(); if (!s) return; this.busy = true; let pause = 3000;
    const next = () => { this.busy = false; setTimeout(() => this.want(), pause); };
    // Right after a window was called to the front the picture still shows the old one.
    if (U.want?.seat === s.n && U.want.until > Date.now() && !s.windows.find(w => w.id === U.want.id)?.f) { pause = 250; return next(); }
    const id = stackOf(s)[0]?.id ?? 0, t0 = performance.now(), px = (big.open ? Math.max(innerWidth, innerHeight) : $('.area').clientWidth) * Math.min(2, devicePixelRatio), mobile = navigator.connection?.type === 'cellular';
    try {
      const w = mobile ? 640 : Math.ceil(clamp(px, 320, big.open ? 1920 : 1280) / 160) * 160, r = await call(`/api/shot?seat=${encodeURIComponent(s.n)}&w=${w}`); if (!r.ok) throw new Error(r.status);
      const url = URL.createObjectURL(await r.blob()), img = new Image(); img.src = url; await img.decode();
      const still = seat(); if (still?.n === s.n && (stackOf(still)[0]?.id ?? 0) === id) this.show(still, id, url); else URL.revokeObjectURL(url);
      pause = clamp((performance.now() - t0) * 1.2, mobile ? 2000 : big.open ? 200 : 600, 4000);
    } catch { /* the seat may just be going down; the next look tells */ }
    next();
  },
  show(s, id, url) {
    const key = `${s.n}/${id}`, old = this.pics.get(key); this.pics.set(key, url); if (old) setTimeout(() => URL.revokeObjectURL(old), 1500);
    for (const [k, u] of this.pics) if (k.startsWith(s.n + '/') && k !== key && !s.windows.some(w => k === `${s.n}/${w.id}`)) { this.pics.delete(k); URL.revokeObjectURL(u); }
    if (view() === 'pad') { const g = $('.glass img'); g.src = url; g.hidden = false; }
    if (big.open) $('img', big).src = url;
    paint();
  },
  big() { const s = seat(), u = s && this.pics.get(`${s.n}/${stackOf(s)[0]?.id ?? 0}`); if (!u) return; $('img', big).src = u; big.showModal(); this.want(); },
};
big.addEventListener('click', () => big.close());

// ------------------------------------------------------------------ touchpad and keyboard
const Remote = {
  ws: null, seat: '', ok: false, why: '', at: 0, move: [0, 0], roll: [0, 0], raf: 0, locks: new Set(),
  want() {
    const s = seat(), need = !document.hidden && U.link === 'on' && page() === 'seats' && view() === 'pad' && on(s) ? s.n : '';
    if (need !== this.seat) this.drop(need);
    if (need && !this.ws && Date.now() >= this.at) this.dial(need);
    if (view() === 'pad') this.hint(s);
  },
  dial(n) {
    const ws = this.ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/remote?seat=${encodeURIComponent(n)}`, ['board', pass()]); this.ok = false;
    ws.onmessage = e => {
      const j = JSON.parse(e.data);
      if (j.ok) { this.ok = true; this.why = ''; } else if (j.cannot) toast(`Das kann der Seat nicht tippen: ${j.cannot}`, true); else if (j.keys === false) toast('Tasten nimmt dieser Seat gerade nicht an, die Maus schon', true); else if (j.error) this.why = j.error;
      this.hint();
    };
    ws.onclose = () => { if (this.ws !== ws) return; this.ws = null; this.ok = false; this.unlock(true); this.at = Date.now() + (this.why ? 5000 : 1000); setTimeout(paint, this.why ? 5100 : 1100); this.hint(); };
  },
  drop(next) { const ws = this.ws; this.ws = null; this.ok = false; this.why = ''; this.seat = next; this.at = 0; this.unlock(true); ws?.close(); const g = $('.glass img'); g.hidden = true; g.removeAttribute('src'); },
  hint(s = seat()) {
    const p = $('.glass p'), t = !s ? '' : !on(s) ? `${s.label} ist aus` : this.why || (this.ok ? `Wischen bewegt die Maus auf ${s.label.replace(' ', '\u00a0')}, Tippen klickt. Zwei Finger scrollen, mit zwei Fingern tippen klickt rechts.` : 'Verbindet sich mit dem Seat');
    if (p.textContent !== t) p.textContent = t; $('.glass').classList.toggle('wait', !this.ok);
  },
  send(...m) { if (this.ok && this.ws?.readyState === 1) this.ws.send(JSON.stringify(m)); },
  /* A finger reports faster than a screen shows: what belongs to one picture travels as one message. */
  soon() { this.raf ||= requestAnimationFrame(() => { this.raf = 0; for (const [k, v] of [['m', this.move], ['s', this.roll]]) if (v[0] || v[1]) { this.send(k, Math.round(v[0] * 10) / 10, Math.round(v[1] * 10) / 10); v[0] = v[1] = 0; } }); },
  go(dx, dy) { this.move[0] += dx; this.move[1] += dy; this.soon(); }, wheel(dx, dy) { this.roll[0] += dx; this.roll[1] += dy; this.soon(); },
  click(b) { this.send('b', b, true); this.send('b', b, false); buzz(8); },
  key(k, down) { this.send('k', k, down); if (!down) this.unlock(); }, tap(k) { this.send('k', k, true); this.send('k', k, false); this.unlock(); },
  lock(k) { const had = this.locks.has(k); this.send('k', k, !had); had ? this.locks.delete(k) : this.locks.add(k); this.shine(); },
  unlock(quiet) { if (!this.locks.size) return; if (!quiet) for (const k of this.locks) this.send('k', k, false); this.locks.clear(); this.shine(); },
  shine() { $$('[data-lock]').forEach(b => { b.classList.toggle('lock', this.locks.has(b.dataset.lock)); b.setAttribute('aria-pressed', this.locks.has(b.dataset.lock)); }); },
};
// The service lets go of every key when it hears nothing for five seconds.
setInterval(() => Remote.send('p'), 1800);

(() => {
  const g = $('.glass'), on_ = new Map(); let most = 0, way = 0, t0 = 0, last = -1e4, spot = [0, 0], drag = false, seen = 0;
  const place = e => { const r = g.getBoundingClientRect(); g.style.setProperty('--x', ((e.clientX - r.left) / r.width * 100).toFixed(1) + '%'); g.style.setProperty('--y', ((e.clientY - r.top) / r.height * 100).toFixed(1) + '%'); };
  g.addEventListener('pointerdown', e => {
    if (e.button > 0) { e.preventDefault(); return Remote.click(e.button === 2 ? 'r' : 'm'); }
    e.preventDefault(); try { g.setPointerCapture(e.pointerId); } catch { /* already gone */ } const t = performance.now(); on_.set(e.pointerId, [e.clientX, e.clientY]);
    if (on_.size === 1) {
      most = 1; way = 0; t0 = seen = t;
      // A tap and at once a second touch that stays: the button is held, as on a laptop.
      if (t - last < 280 && Math.hypot(e.clientX - spot[0], e.clientY - spot[1]) < 40) { drag = true; Remote.send('b', 'l', true); }
    } else most = Math.max(most, on_.size);
    place(e); g.classList.add('on', 'used');
  });
  g.addEventListener('pointermove', e => {
    const f = on_.get(e.pointerId); if (!f) return; const dx = e.clientX - f[0], dy = e.clientY - f[1], t = performance.now(), v = Math.hypot(dx, dy) / Math.max(4, t - seen);
    f[0] = e.clientX; f[1] = e.clientY; way += Math.hypot(dx, dy); seen = t; if (on_.keys().next().value === e.pointerId) place(e);
    if (most > 1) { if (on_.size > 1) Remote.wheel(-dx * 0.35, -dy * 0.35); return; }
    // Slow is exact, fast crosses the screen in one stroke.
    const gain = clamp(seat()?.out?.w || 1920, 1280, 2560) / 620 * clamp(0.45 + v * 0.95, 0.45, 2); if (way > 3) Remote.go(dx * gain, dy * gain);
  });
  const up = (e, lost) => {
    if (!on_.delete(e.pointerId) || on_.size) return; const t = performance.now(); g.classList.remove('on');
    if (drag) { drag = false; Remote.send('b', 'l', false); last = -1e4; return; }
    if (lost || t - t0 > 240 || way > 12) return;
    Remote.click(['l', 'l', 'r', 'm'][most] || 'l'); if (most === 1) { last = t; spot = [e.clientX, e.clientY]; } g.classList.remove('hit'); void g.offsetWidth; g.classList.add('hit');
  };
  g.addEventListener('pointerup', e => up(e)); g.addEventListener('pointercancel', e => up(e, true));
  g.addEventListener('wheel', e => { e.preventDefault(); Remote.wheel(e.deltaX * 0.3, e.deltaY * 0.3); }, { passive: false });

  for (const b of $$('[data-button]')) { const k = b.dataset.button, off = () => { if (b.classList.contains('down')) { b.classList.remove('down'); Remote.send('b', k, false); } }; b.addEventListener('pointerdown', e => { b.setPointerCapture(e.pointerId); b.classList.add('down'); buzz(8); Remote.send('b', k, true); }); b.addEventListener('pointerup', off); b.addEventListener('pointercancel', off); }

  const KEYS = [['Escape', 'Esc'], ['Tab', 'Tab'], ['!Ctrl', 'Strg'], ['!Alt', 'Alt'], ['!Shift', 'Umschalt'], ['!Super', 'Super'], ['Left', '←', 'Pfeil links'], ['Up', '↑', 'Pfeil hoch'], ['Down', '↓', 'Pfeil runter'], ['Right', '→', 'Pfeil rechts'], ['Backspace', '⌫', 'Löschen'], ['Space', 'Leer', 'Leertaste'], ['Delete', 'Entf'], ['PageUp', 'Bild ↑'], ['PageDown', 'Bild ↓'], ['Home', 'Pos1'], ['End', 'Ende'], ...Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, `F${i + 1}`])];
  const row = $('.keyrow'); row.innerHTML = safe(KEYS.map(([k, t, l]) => k[0] === '!' ? h`<button type="button" data-lock="${k.slice(1)}" aria-pressed="false">${t}</button>` : h`<button type="button" data-press="${k}"${l && h` aria-label="${l}"`}>${t}</button>`));
  let b = null, wait = 0, held = false;
  // The row can be pushed sideways, so a key counts when the finger lifts or stays.
  row.addEventListener('pointerdown', e => { b = e.target.closest('[data-press]'); if (!b) return; held = false; b.classList.add('down'); wait = setTimeout(() => { held = true; Remote.key(b.dataset.press, true); buzz(8); }, 160); });
  const lift = ok => { if (!b) return; clearTimeout(wait); b.classList.remove('down'); if (held) Remote.key(b.dataset.press, false); else if (ok) { Remote.tap(b.dataset.press); buzz(8); } b = null; };
  addEventListener('pointerup', () => lift(true)); addEventListener('pointercancel', () => lift(false));
  row.addEventListener('click', e => { const l = e.target.closest('[data-lock]'); if (l) { Remote.lock(l.dataset.lock); buzz(8); } });

  // Every letter goes over as it is typed. Suggestions and corrections rewrite whole words, so the difference is what counts.
  const box = $('.type input'); let had = []; $('.type button').append(document.createRange().createContextualFragment(safe(ic('enter'))));
  const fresh = () => { box.value = ''; had = []; };
  box.addEventListener('input', () => {
    const v = [...box.value]; let i = 0; while (i < had.length && i < v.length && had[i] === v[i]) i++;
    for (let n = had.length - i; n > 0; n--) { Remote.send('k', 'Backspace', true); Remote.send('k', 'Backspace', false); }
    const locked = Remote.locks.size > 0; if (v.length > i) Remote.send('t', v.slice(i).join('')); had = v;
    if (locked && v.length > i) { Remote.unlock(); fresh(); }
  });
  box.addEventListener('keydown', e => { if (e.isComposing) return; if (e.key === 'Backspace' && !box.value) Remote.tap('Backspace'); if (e.key === 'Escape') { e.preventDefault(); Remote.tap('Escape'); } });
  $('.type').addEventListener('submit', e => { e.preventDefault(); Remote.tap('Enter'); buzz(8); fresh(); });
  $('.type button').addEventListener('pointerdown', e => { if (document.activeElement === box) e.preventDefault(); });
})();

// ------------------------------------------------------------------ start
(() => {
  const asked = new URLSearchParams(location.search), p = asked.get('p'), from = history.state?.tab;
  code(); history.replaceState(from ? { tab: from } : null, '', '/'); if (from) show(from);
  if (p) arrive(p, asked.get('d'));
  listen(); awake(); draw();
  // How wide a name is depends on both.
  addEventListener('resize', paint); document.fonts?.ready.then(paint);
})();
