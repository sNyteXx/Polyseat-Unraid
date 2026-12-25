'use strict';
/*
 * The board on the phone. The service sends every change over one event stream, this file draws it, and what the person
 * wants goes back as a name from the service's own list of actions. fps.js has how a game runs, remote.js the live picture and the
 * touchpad.
 */
const $ = (s, r = document) => r.querySelector(s), $$ = (s, r = document) => [...r.querySelectorAll(s)];
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const de = (x, n = 0) => Number(x).toLocaleString('de-DE', { minimumFractionDigits: n, maximumFractionDigits: n });
// Before the first tap no browser allows it, and says so in its console.
const buzz = p => { try { navigator.userActivation?.hasBeenActive !== false && navigator.vibrate?.(p); } catch { /* not allowed here */ } };
const calm = matchMedia('(prefers-reduced-motion: reduce)'), wide = matchMedia('(min-width: 700px) and (min-height: 520px)');

// ------------------------------------------------------------------ drawing
/* Everything that goes into the page passes through h``: what is not markup made here is escaped. */
class Html { constructor(t) { this.t = t; } }
const esc = s => String(s).replace(/[&<>"'`]/g, c => `&#${c.charCodeAt(0)};`);
const safe = v => v instanceof Html ? v.t : Array.isArray(v) ? v.map(safe).join('') : v === null || v === undefined || typeof v === 'boolean' ? '' : esc(v);
/* false and null leave nothing behind, so that a condition can stand in the text; an aria state is written out instead. */
const h = (s, ...v) => new Html(s.raw.reduce((a, t, i) => a + (typeof v[i - 1] === 'boolean' && /aria-\w+="$/.test(s.raw[i - 1]) ? v[i - 1] : safe(v[i - 1])) + t));

/* Changes the page into the new markup with as few touches as possible: focus, scrolling, pictures and running
   transitions survive. Children with data-key are found again wherever they moved. */
function sync(a, b) {
  const known = new Map(); for (const c of a.children) if (c.dataset.key) known.set(c.dataset.key, c);
  let at = a.firstChild;
  for (const n of [...b.childNodes]) {
    const key = n.nodeType === 1 && n.dataset.key, same = key ? known.get(key) : at && at.nodeType === n.nodeType && at.nodeName === n.nodeName && !(at.nodeType === 1 && at.dataset.key) ? at : null;
    if (!same || same.nodeName !== n.nodeName) { a.insertBefore(n, at); continue; }
    known.delete(key);
    if (same === at) at = at.nextSibling; else a.insertBefore(same, at);
    patch(same, n);
  }
  while (at) { const x = at; at = at.nextSibling; x.remove(); }
}
function patch(a, b) {
  if (a.nodeType !== 1) { if (a.data !== b.data) a.data = b.data; return; }
  // A finger is on it, or it looks after itself.
  if (a.classList.contains('held') || a.classList.contains('drag') || a.dataset.keep !== undefined) return;
  for (const { name, value } of [...b.attributes]) if (a.getAttribute(name) !== value) a.setAttribute(name, value);
  for (const { name } of [...a.attributes]) if (!b.hasAttribute(name)) a.removeAttribute(name);
  sync(a, b);
}
const memo = {}, sheet = $('.sheet');
function part(name, html) {
  const t = safe(html); if (memo[name] === t) return; memo[name] = t;
  const x = document.createElement('template'); x.innerHTML = t; sync($(`[data-p="${name}"]`), x.content);
}
const put = (name, text) => { const e = $(`[data-b="${name}"]`), t = String(text); if (e.textContent !== t) { e.textContent = t; remeasure(); } };

const ICONS = {
  chip: '<rect x="7" y="7" width="10" height="10" rx="2"/><path d="M10 7V3.5M14 7V3.5M10 20.5V17M14 20.5V17M7 10H3.5M7 14H3.5M20.5 10H17M20.5 14H17"/>',
  play: '<path d="M8.5 5.6v12.8L18.5 12 8.5 5.6Z" fill="currentColor"/>', gauge: '<path d="M4.6 18a9 9 0 1 1 14.8 0M12 13.5l4-5"/>',
  seat: '<rect x="3" y="4.5" width="18" height="12" rx="2"/><path d="M8.5 20h7M12 16.5V20"/>',
  pad: '<path d="M7 7.5h10a5 5 0 0 1 4.9 6l-.6 2.9a2.6 2.6 0 0 1-4.6 1L15 15.5H9l-1.7 1.9a2.6 2.6 0 0 1-4.6-1L2.1 13.5A5 5 0 0 1 7 7.5Z"/><path d="M8 10v3M6.5 11.5h3M15.5 10.5v.01M17.5 12.5v.01"/>',
  sys: '<path d="M3 12h4l2.5-7 5 14 2.5-7h4"/>', restart: '<path d="M20 11.5a8 8 0 1 0-2.3 5.9M20 5.5v6h-6"/>', power: '<path d="M12 3v8M7.2 6.4a8 8 0 1 0 9.6 0"/>',
  loop: '<path d="M4 12a8 8 0 0 1 13.5-5.8L20 8.5M20 4v4.5h-4.5M20 12a8 8 0 0 1-13.5 5.8L4 15.5M4 20v-4.5h4.5"/>',
  fit: '<path d="M4 9V5.5A1.5 1.5 0 0 1 5.5 4H9M15 4h3.5A1.5 1.5 0 0 1 20 5.5V9M20 15v3.5a1.5 1.5 0 0 1-1.5 1.5H15M9 20H5.5A1.5 1.5 0 0 1 4 18.5V15"/>',
  moon: '<path d="M20 14.3A8.5 8.5 0 1 1 9.7 4 7 7 0 0 0 20 14.3Z"/>', close: '<path d="M6 6l12 12M18 6 6 18"/>',
  tv: '<rect x="2.5" y="5" width="19" height="12" rx="1.8"/><path d="M7 20.5h10"/>', tablet: '<rect x="3" y="5" width="18" height="14" rx="2"/><path d="M18 11v2"/>',
  laptop: '<rect x="4.5" y="5" width="15" height="10.5" rx="1.8"/><path d="M2.5 19h19"/>', pc: '<rect x="3" y="4.5" width="12.5" height="10" rx="1.6"/><path d="M6.5 18.5h6M9.3 14.5v4"/><rect x="18" y="4.5" width="4" height="14" rx="1.2"/>',
  windows: '<rect x="3.5" y="9" width="17" height="10.5" rx="2"/><path d="M6 6.2h12M8.5 3.6h7"/>', touch: '<rect x="3.5" y="4" width="17" height="16" rx="2.5"/><path d="M3.5 15h17M12 15v5"/>',
  grid: '<rect x="4" y="4" width="7" height="9.5" rx="1.6"/><rect x="13" y="4" width="7" height="9.5" rx="1.6"/><path d="M4 17.5h7M13 17.5h7"/>',
  mouse: '<rect x="7" y="3.5" width="10" height="17" rx="5"/><path d="M12 7.2v3"/>',
  keys: '<rect x="2.5" y="6.5" width="19" height="11" rx="2"/><path d="M6 10.2v.01M9 10.2v.01M12 10.2v.01M15 10.2v.01M18 10.2v.01M8 14h8"/>', back: '<path d="M9.5 6H20v12H9.5L4 12l5.5-6ZM12.5 9.8l4.4 4.4M16.9 9.8l-4.4 4.4"/>',
  check: '<path d="M5 12.5 10 17.5 19.5 7"/>', go: '<path d="M9 5.5 15.5 12 9 18.5"/>', enter: '<path d="M19.5 6v5a3 3 0 0 1-3 3H5M9 9.5 4.5 14 9 18.5"/>', later: '<circle cx="12" cy="13" r="7.5"/><path d="M12 9v4.2l2.6 1.6M9.5 3h5"/>',
  warn: '<path d="M12 4 21 19.5H3L12 4Z"/><path d="M12 10v4.5M12 17v.01"/>', bell: '<path d="M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 2h-15l1.5-2ZM10 21h4"/>', stop: '<circle cx="12" cy="12" r="8.5"/><path d="M9 9l6 6M15 9l-6 6"/>',
  up: '<path d="M12 19V6M6 11.5 12 5.5l6 6M5 21h14"/>', link: '<path d="M10 14a4 4 0 0 0 6 .5l3-3a4 4 0 0 0-5.6-5.6l-1 1M14 10a4 4 0 0 0-6-.5l-3 3a4 4 0 0 0 5.6 5.6l1-1"/>', home: '<path d="M4 11.5 12 4.5l8 7M6 10v9.5h12V10M10 19.5v-5h4v5"/>',
};
const ic = (n, s = 22) => new Html(`<svg class="ic" viewBox="0 0 24 24" width="${s}" height="${s}" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICONS[n] || ''}</svg>`);

// ------------------------------------------------------------------ what is known
/* What the service said last, section by section. */
const S = {};
/* What only this page knows. */
const U = { pass: '', code: '', me: null, tab: 'start', view: null, link: 'wait', skew: 0, pin: '', pairing: false, chart: 'temp', sheet: null, saw: 0, order: {} };
/* What this device remembers: the seat, and what was last sent where. */
const keep = (() => { try { return JSON.parse(localStorage.board) || {}; } catch { return {}; } })();
const save = () => { try { localStorage.board = JSON.stringify(keep); } catch { /* private window */ } };
for (const k of ['app', 'dev', 'used']) keep[k] ??= {};
/* What lets this device in. It stands alone, so that no other tab writes something older over it. */
const pass = () => { try { return localStorage.pass || U.pass; } catch { return U.pass; } };
const call = (path, o = {}) => fetch(path, { ...o, headers: { ...o.headers, Authorization: `Bearer ${pass()}` } });
const order = (what, args) => call('/api/do', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ do: what, ...args }) });

const now = () => Date.now() / 1000 + U.skew;
// A number and its unit stay on one line.
const dur = s => s < 60 ? `${Math.max(0, Math.floor(s))}\u00a0s` : s < 3570 ? `${Math.round(s / 60)}\u00a0min` : `${Math.floor((s + 30) / 3600)}:${String(Math.floor((s + 30) / 60) % 60).padStart(2, '0')}\u00a0h`;
const clock = t => new Date(t * 1000).toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' });

const seats = () => S.seats || [], on = s => s?.state === 'running', dev = id => (S.devices || []).find(d => d.id === id);
const seat = () => seats().find(s => s.n === keep.seat) || seats()[0];
const num = s => s.label.match(/\d+/)?.[0] || seats().indexOf(s) + 1;
const shelf = s => S.games?.[s?.n]?.games || [], entry = (s, id) => shelf(s).find(g => g.id === id);
const busy = () => !!S.job && !S.job.done && !S.job.error;
const state = () => S.play?.state || '';
const page = () => U.tab === 'start' && wide.matches ? 'seats' : U.tab;
const view = () => U.view || (on(seat()) ? 'win' : 'games');

const onto = d => d.kind !== 'pc' ? `Aufs ${d.n}` : /pc|rechner/i.test(d.n) ? `Auf den ${d.n}` : `Auf ${d.n}`, low = t => t[0].toLowerCase() + t.slice(1), high = t => t[0].toUpperCase() + t.slice(1);
/* What an entry started may be long over when nobody looks, so without a picture only a game counts. */
const entryOf = s => s.streams.length ? s.app : null, what = s => s.game?.n || entryOf(s)?.n || 'Desktop';
const SIZES = { '3840x2160': '4K', '2560x1440': '1440p', '1920x1080': '1080p', '1280x720': '720p' };
const size = (w, h) => SIZES[`${w}x${h}`] || `${w}\u00a0×\u00a0${h}`;
const both = list => list.length > 1 ? `${list.slice(0, -1).join(', ')} und ${list.at(-1)}` : list.join('');
function where(s) {
  if (!on(s)) return '';
  if (!s.streams.length) return s.off ? `ohne Bild, geht um ${clock(s.off)} aus` : 'läuft ohne Bild';
  // The size is that of the device that opened the entry. If another one took the picture over, it is not known.
  const a = s.app, mode = a?.w && s.streams.length === 1 && s.streams[0] === a.dev ? `, ${size(a.w, a.h)}, ${a.fps}\u00a0Hz${a.hdr ? ', HDR' : ''}` : '';
  return `auf ${both(s.streams.map(id => dev(id)).map(d => d ? `dem ${d.n}` : 'einem unbekannten Gerät'))}${mode}`;
}
/* The screens, those paired with this seat first, the one used last at the very front. */
function screens(s) {
  const rank = d => (d.seats.includes(s.n) ? 0 : 4) + (keep.dev[s.n] === d.id ? 0 : 1) + (d.by === 'hand' ? 1 : 0);
  return [...(S.devices || [])].sort((a, b) => rank(a) - rank(b));
}
/* Those with a button of their own, n at the most. Of many, one that this seat has never met is not among them. */
const near = (s, n) => { const all = screens(s), met = all.filter(d => d.seats.includes(s.n)).length; return all.slice(0, all.length > 3 && met ? Math.min(met, n) : n); };
/* The games, those started from here first. */
function games(s) {
  const used = keep.used[s.n] || [], at = g => { const i = used.indexOf(g.id); return i < 0 ? 99 : i; };
  return [...shelf(s)].sort((a, b) => at(a) - at(b));
}
const chosen = s => entry(s, keep.app[s.n]) || games(s)[0];

const dead = new Set(); // covers that turned out to be empty
const hue = t => [...t].reduce((a, c) => (a * 31 + c.codePointAt(0)) % 360, 7);
const cover = (s, g) => {
  const url = g.art && `/api/art?seat=${encodeURIComponent(s.n)}&id=${g.id}&v=${encodeURIComponent(g.art)}`;
  return h`<span class="pic" style="--hue:${hue(g.n)}"><em>${[...g.n][0] || '?'}</em>${url && !dead.has(url) && h`<img src="${url}" alt="" decoding="async">`}</span>`;
};
document.addEventListener('error', e => { const u = e.target.getAttribute?.('src'); if (u?.startsWith('/api/art')) { dead.add(u); paint(); } }, true);

// ------------------------------------------------------------------ the service
let stream = null, heard = 0, late = 0, again = 0;
const off = () => { late = 0; if (U.link !== 'off') { U.link = 'off'; paint(); } };
// A short gap is not worth a word: what comes back in time never shows.
const doubt = () => { late ||= setTimeout(off, 3500); };
/* One answer without an end, which brings every change. An EventSource would do the same, but cannot show the key. */
async function listen() {
  clearTimeout(again); if (stream || document.hidden) return; if (!pass()) return gate();
  const me = stream = new AbortController(); heard = Date.now(); doubt();
  try {
    const r = await call('/api/events', { signal: me.signal });
    if (r.status === 401 && stream === me) { hush(); return gate(); }
    if (r.ok) { const read = r.body.pipeThrough(new TextDecoderStream()).getReader(); let rest = ''; for (let x; !(x = await read.read()).done;) { const all = (rest + x.value).split('\n\n'); rest = all.pop(); all.forEach(news); } }
  } catch { /* the way there is gone, or nobody looks any more */ }
  if (stream === me) { stream = null; doubt(); again = setTimeout(listen, 1500); }
}
const hush = () => { const x = stream; stream = null; x?.abort(); };
function news(text) {
  // Line by line: a title of a window may contain what only a regular expression takes for the end of a line.
  let kind = '', data = null; for (const l of text.split('\n')) if (l.startsWith('event: ')) kind = l.slice(7); else if (l.startsWith('data: ')) data = JSON.parse(l.slice(6));
  heard = Date.now();
  if (kind === 'hello') {
    U.skew = data.now - Date.now() / 1000; U.me = data.me; remember(); $('.gate')?.remove(); if (U.code) { U.code = ''; toast('Dieses Gerät ist schon verbunden'); }
    // The service was updated, or the phone showed a kept page from before. Once is enough, whatever comes then.
    if (data.version !== document.documentElement.dataset.version && sessionStorage.version !== data.version) { sessionStorage.version = data.version; location.reload(); }
  }
  if (kind) return;
  clearTimeout(late); late = 0;
  const first = U.link !== 'on', had = S.job, keys = S.set?.keys; U.link = 'on'; Object.assign(S, data); if (data.fps) Track.feed();
  if (S.job && !S.job.done) U.saw = S.job.id;
  if (S.job?.done && had && !had.done && S.job.id === U.saw) finished(S.job);
  if (S.job?.error && had && !had.error && S.job.id === U.saw) failed(S.job);
  if (data.alerts || data.pair) tidy();
  if (first) { feed(); Chip.settle(1.5); }
  const x = U.sheet, one = (x?.code || x?.line) && keys && S.set.keys.find(k => !keys.some(y => y.id === k.id));
  if (one) { if (x.k === 'invite') shut(); else x.code = x.line = x.res = ''; buzz([15, 50, 15]); toast(`${one.name} ist verbunden`); }
  paint();
}
// While somebody looks, the processor's numbers come every second. Silence means the way is gone, whatever the socket says.
setInterval(() => { if (stream && Date.now() - heard > 9000) { hush(); off(); listen(); } else if (busy() || U.sheet?.live) paint(); }, 1000);
document.addEventListener('visibilitychange', () => { if (document.hidden) hush(); else { listen(); awake(); } });
addEventListener('online', () => { hush(); listen(); });

/* Asks the service for one of its actions. Returns its answer, or null after telling the person why not. */
async function api(what, args = {}) {
  let r; try { r = await order(what, args); } catch { toast('Keine Verbindung zum Server', true); return null; }
  const j = await r.json().catch(() => ({}));
  if (r.ok) return j;
  if (r.status === 401) { hush(); gate(); return null; }
  if (j.ask) { const way = await ask(j.ask, j.ways); return way ? api(what, { ...args, ...way.with }) : null; }
  buzz([40, 60, 40]); toast(j.error || `Das hat nicht geklappt (${r.status})`, true); return null;
}

// ------------------------------------------------------------------ letting this device in
/* Without a key there is nothing to see. A code for one comes from Unraid or from a device that is in, as a picture with
   a link in it or as something to type. */
function gate() {
  if (U.code) return join(U.code); if ($('.gate')) return; for (const d of $$('dialog[open]')) d.close();
  const g = document.createElement('form'); g.className = 'gate';
  g.innerHTML = safe(h`<h1>Dieses Gerät verbinden</h1><p>Den Code zeigt Unraid auf der Seite von Polyseat unter »Connect a device«. Ein Gerät, das schon verbunden ist, zeigt ihn unter System.</p><input aria-label="Code" placeholder="ABCD-EFGH" maxlength="12" autocomplete="off" autocorrect="off" autocapitalize="characters" spellcheck="false"><button class="pill">Verbinden</button><p class="err" role="alert"></p>`);
  g.addEventListener('submit', e => { e.preventDefault(); const code = $('input', g).value.trim(); if (code) join(code); }); document.body.append(g);
}
async function join(code) {
  U.code = ''; gate(); const say = t => { $('.gate .err').textContent = t; }, b = $('.gate .pill'); say(''); b.disabled = true;
  const r = await fetch('/api/join', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ code, name: await model() }) }).catch(() => null), j = await r?.json().catch(() => ({})); b.disabled = false;
  if (!r?.ok) { buzz([40, 60, 40]); return say(r ? j.error || `Das hat nicht geklappt (${r.status})` : 'Keine Verbindung zum Server. Bist du im WLAN zu Hause?'); }
  U.pass = j.key; U.told = false; try { localStorage.pass = j.key; } catch { /* only until the page is closed, then */ }
  // Or the browser may throw it away when it needs room.
  navigator.storage?.persist?.().catch(() => {}); $('.gate')?.remove(); buzz([15, 50, 15]); toast('Dieses Gerät ist verbunden'); hush(); listen();
}
/* The worker behind the notifications cannot look where the page keeps its key. */
const remember = () => { if (!U.told) globalThis.caches?.open('pass').then(c => c.put('/pass', new Response(pass()))).then(() => { U.told = true; }, () => {}); };
/* What to call this device, until somebody gives it a better name. */
async function model() {
  const v = await navigator.userAgentData?.getHighEntropyValues(['model']).catch(() => null), at = navigator.userAgent;
  return v?.model || ['iPhone', 'iPad', 'Android', 'Windows', 'Macintosh', 'Linux'].find(x => at.includes(x))?.replace('Macintosh', 'Mac') || 'Browser';
}
const code = () => { const t = location.hash.slice(1); if (/^[A-Za-z0-9-]{8,9}$/.test(t)) { U.code = t; history.replaceState(history.state, '', location.pathname + location.search); } };
addEventListener('hashchange', () => { code(); if (U.code) { hush(); listen(); } });
let toastT = 0;
/* Shown anew each time, because that puts it above everything, also above an open sheet. */
function toast(t, bad = false) { const e = $('.toast'); e.textContent = t; e.classList.toggle('bad', bad); e.hidePopover?.(); e.showPopover?.(); e.classList.add('on'); clearTimeout(toastT); toastT = setTimeout(() => e.classList.remove('on'), 2200 + t.length * (bad ? 70 : 30)); }
/* Where the board itself is in view, it shows why anyway. */
function failed(j) { if (U.tab === 'start' || wide.matches) return; buzz([40, 60, 40]); toast(`${j.title}: ${j.error}`, true); }
function finished(j) { buzz([20, 60, 30]); toast(j.kind === 'go' ? `${j.title}: läuft` : `${j.title}: fertig`); setTimeout(() => { if (S.job?.id === j.id && S.job.done) api('dismiss'); }, 1500); }

// ------------------------------------------------------------------ board
const OWNER = { ki: 'Die GPU gehört gerade der KI', frei: 'Die GPU ist frei', vm: 'Die GPU gehört der virtuellen Maschine', polyseat: 'Die GPU gehört Polyseat' };
function head() {
  const p = S.play, up = seats().filter(on), j = S.job; let t = 'Bereit', sub = OWNER[S.gpu?.owner] || ''; const e = p?.last;
  if (U.link === 'off') { t = 'Keine Verbindung'; sub = 'Bist du im WLAN zu Hause?'; }
  else if (!p) { t = 'Polyseat'; sub = 'Einen Moment'; }
  else if (busy()) { const i = j.steps.findIndex(s => s.s === 'now'); t = j.title; sub = i < 0 ? 'Einen Moment' : `Schritt ${i + 1} von ${j.steps.length}`; }
  else if (p.state === 'starting') { t = 'Polyseat startet'; sub = 'Das dauert meist gut eine Minute'; }
  else if (p.state === 'stopping') { t = 'Polyseat fährt runter'; sub = 'Danach ist die GPU wieder frei'; }
  else if (p.state === 'busy') { t = 'Gerade beschäftigt'; sub = 'In Unraid läuft eine Aktion von Polyseat'; }
  else if (p.state === 'recover') { t = 'Nicht sauber beendet'; sub = 'Die letzte Session ist abgebrochen'; }
  else if (p.state === 'running') {
    t = up.length > 1 ? `${up.length === 2 ? 'Beide' : `Alle ${up.length}`} Seats laufen` : up.length ? `${up[0].label}: ${what(up[0])}` : 'Kein Seat läuft';
    sub = p.since ? `Seit ${dur(now() - p.since)}` : ''; const end = Math.min(p.until || Infinity, p.sleep || Infinity);
    if (end < Infinity) sub += `${sub ? ', endet' : 'Endet'} ${p.sleep === end ? 'um' : 'spätestens um'} ${clock(end)}`;
  } else if (S.gpu?.owner === 'vm') t = 'Virtuelle Maschine läuft';
  else if (e?.t && e.reason !== 'stop-requested' && now() - e.at < 7200) sub = `Um ${clock(e.at)} beendet. ${e.t}`;
  part('head', h`<h1>${t}</h1><p>${sub}</p>`);
}
function notes() {
  const p = S.play || {}, out = U.link === 'off' ? [] : (S.pair || []).map(x => h`<div class="note hot" data-key="p${x.id}">${ic('link')}<span><b>${x.name} möchte zu ${seats().find(s => s.n === x.seat)?.label || x.seat}</b></span><button class="pill" data-act="pairing" data-v="${x.id}">PIN eingeben</button></div>`);
  for (const a of U.link === 'off' ? [] : [...S.alerts || []].sort((a, b) => b.lv - a.lv)) {
    const pill = (act, v, t, q) => h`<button class="pill${q && ' quiet'}" data-act="${act}" data-v="${v}">${t}</button>`;
    const look = () => h`<button class="pill look" data-act="tab" data-v="system" aria-label="Ansehen">${ic('go')}</button>`, does = { ram: look, disk: look, end: () => p.extend && pill('extend', 60, '+1 h'), off: () => '', sleep: () => [pill('sleep', 30, '+30 min'), pill('sleep', 0, 'Aus', true)] }[a.k];
    if (does) out.push(h`<div class="note${a.lv > 1 && ' hot'}" data-key="a${a.k}">${ic({ ram: 'warn', disk: 'warn', sleep: 'moon' }[a.k] || 'later')}<span><b>${a.t}</b>${a.b && h`<small>${a.b}</small>`}</span>${does()}</div>`);
  }
  part('notes', out);
}
function readout() {
  const g = S.gpu || {}, c = S.cpu || {}, dash = '–', ok = g.ok, off = U.link !== 'on' || !S.cpu;
  put('temp', ok ? g.temp : dash); put('load', ok ? g.load : dash); put('watt', ok ? g.watt : dash); put('limit', ok && g.limit ? `von ${g.limit} W` : 'Leistung');
  put('vram', ok ? de(g.vram, 1) : dash); put('total', g.total ? `von ${de(g.total)} GB VRAM` : 'VRAM'); put('cpu', S.cpu ? c.load : dash);
  put('cpusub', ['CPU', c.temp != null && `${c.temp} °C`, c.watt != null && `${c.watt} W`].filter(Boolean).join(', '));
  $('.hero').classList.toggle('off', off);
}
/* The numbers behind the picture. While nobody here can read the card, it stays dark instead of making something up. */
function feed() {
  const g = S.gpu || {}, c = S.cpu, own = g.owner || 'frei', ok = g.ok;
  document.documentElement.dataset.own = own;
  Chip.set({ owner: own, load: ok ? g.load / 100 : 0, vram: ok && g.total ? g.vram / g.total : 0, watt: ok && g.limit ? g.watt / g.limit : 0, dim: U.link === 'on' ? 0 : 1, work: busy() || g.moving || ['starting', 'stopping'].includes(state()) ? 1 : 0, ...(c && { cpu: c.load / 100, threads: c.t.map(x => x / 100), p: c.p }) });
}

function jobView(j) {
  const at = j.steps.findIndex(s => s.s === 'now' || s.s === 'fail'), s = j.steps[at], next = j.steps[at + 1], spent = s ? now() - s.at : 0;
  const left = j.steps.reduce((a, x, i) => a + (x.s === 'wait' ? x.e : i === at ? Math.max(0, x.e - spent) : 0), 0);
  const bars = h`<div class="bars">${j.steps.map((x, i) => h`<i class="${x.s}" style="flex-grow:${Math.max(3, x.e)};${i === at && x.s === 'now' && `--w:${clamp(1 - Math.exp(-spent / x.e * 1.6), 0.04, 0.96).toFixed(2)}`}"></i>`)}</div>`;
  if (j.error) return h`<div class="job">${bars}<b>${j.stays || !s ? j.title : s.t}</b><p class="err" role="alert">${j.error}</p><div class="btns">${j.stays ? h`<button class="pill" data-hold="undo"><i></i><span>Wieder ausschalten</span></button>` : j.kind === 'go' && U.sent?.job === j.id && h`<button class="pill" ${begins(U.sent.device, U.sent.seat, U.sent.app)}><i></i><span>Noch mal</span></button>`}<button class="pill quiet" data-act="dismiss">${j.stays ? 'Neu wählen' : 'Schließen'}</button></div></div>`;
  return h`<div class="job">${bars}<b>${j.done ? 'Fertig' : s?.t || 'Einen Moment'}</b>${j.hint ? h`<p class="hint" role="alert">${j.hint}</p>` : h`<p class="next"><span>${next ? `danach: ${next.t}` : ''}</span><span>${!j.done && left > 4 ? `noch etwa ${dur(Math.ceil(left / 5) * 5)}` : ''}</span></p>`}${j.kind === 'go' && !j.done && h`<button class="pill quiet" data-act="cancel">Doch nicht</button>`}</div>`;
}
/* What a button carries that starts something on a device. It has to be held: a start takes two minutes, cannot be stopped
   halfway, and whoever computes on the card loses it. */
const begins = (d, s, app) => h`data-hold="go" data-own="polyseat" data-dev="${d}" data-seat="${s}" data-app="${app ?? ''}"`, KEEP = 'halten zum Starten';
/* And one that only brings the picture of something that runs to another device. For that a tap is enough. */
const moves = (d, s, app) => h`data-act="go" data-dev="${d}" data-seat="${s}" data-app="${app ?? ''}"`;
function sendRow(s, g) {
  const all = screens(s), list = near(s, 3), can = !busy() && U.link === 'on';
  // The rest waits behind an arrow. If three are here and the rest has never met this seat, the names need its room more.
  const more = all.length > list.length && (list.length < 3 || !all[0].seats.includes(s.n) || all[3].seats.includes(s.n));
  if (!list.length) return h`<p class="none">Noch kein Gerät gekoppelt. Öffne Moonlight auf dem Gerät und wähle ${s.label}, dann fragt das Board hier nach der PIN.</p>`;
  return h`<div class="send">${list.map((d, i) => h`<button class="go${!i && ' main'}${!d.seats.includes(s.n) && ' far'}" data-key="${d.id}" ${begins(d.id, s.n, g?.id)}${!can && h` disabled`}><i></i>${ic(d.kind, 20)}<span>${i ? d.n : h`${onto(d)}<small>${KEEP}</small>`}</span></button>`)}${more && h`<button class="go" style="flex:0 0 54px" data-key="more" data-act="more" data-seat="${s.n}" data-app="${g?.id ?? ''}" aria-label="Weitere Geräte">${ic('go')}</button>`}</div>`;
}
function startView() {
  const s = seat(), g = s && chosen(s);
  if (!s) return h`<p class="none">Polyseat ist auf diesem Server noch nicht eingerichtet. Das geht in Unraid unter Einstellungen.</p>`;
  if (S.gpu?.owner === 'vm') return h`<p class="none">Zum Spielen auf einem Seat halte »Polyseat« gedrückt. Die virtuelle Maschine fährt dann erst herunter.</p>`;
  const seg = seats().length > 1 && h`<div class="mini" role="group" aria-label="Seat">${seats().map(x => h`<button data-act="seat" data-v="${x.n}" aria-pressed="${x === s}" aria-label="${x.label}">${num(x)}</button>`)}</div>`;
  return h`${lastTile()}<div class="head2"><h2>Startet auf ${s.label}</h2>${seg}</div>
    <div class="games">${games(s).map(x => h`<button data-key="${s.n}-${x.id}" data-act="game" data-v="${x.id}" aria-pressed="${x === g}">${cover(s, x)}<span>${x.n}</span></button>`)}</div>${sendRow(s, g)}`;
}
function runView() {
  const p = S.play, rows = seats().filter(s => s.state !== 'absent').map(s => {
    const d = on(s) && !s.streams.length && screens(s).find(x => x.seats.includes(s.n)), wait = !on(s) && (s.busy || s.state !== 'stopped');
    return h`<div class="srow${on(s) && ' on'}" data-key="${s.n}"><button data-act="open" data-v="${s.n}"><em>${num(s)}</em><span><b>${on(s) ? what(s) : wait ? LONG[s.state] || 'Einen Moment' : 'Aus'}</b><small>${on(s) ? s.off ? `läuft bis ${clock(s.off)}` : where(s) : s.error || (wait ? !LONG[s.state] && s.busy : 'startet beim Senden mit')}</small></span>${on(s) && !d && !rate(s) && ic('go')}</button>${rate(s) > 0 && h`<button class="live" data-act="live" data-v="${s.n}" aria-label="${rate(s)} FPS, ansehen"><b>${rate(s)}</b><small>FPS</small></button>`}${on(s) ? d && h`<button class="pill" ${moves(d.id, s.n)}${busy() && h` disabled`}>${onto(d)}</button>` : h`<button class="pill" data-hold="seaton:${s.n}"${(wait || busy()) && h` disabled`}><i></i><span>Starten</span></button>`}</div>`;
  });
  return h`${!seats().some(s => s.streams.length || s.game) && lastTile()}${rows}<div class="pair"><button class="tile${p.sleep && ' lit'}" data-act="sheet" data-v="sleep">${ic('moon')}<span>Sleep-Timer<small>${p.sleep ? `aus um ${clock(p.sleep)}` : 'aus'}</small></span></button><button class="tile" data-act="extend" data-v="60"${(!p.extend || !p.until) && h` disabled`}>${ic('later')}<span>1 Stunde länger<small>${p.until ? `bis ${clock(p.until + 3600)}` : 'ohne festes Ende'}</small></span></button></div>`;
}
const LONG = { starting: 'Fährt hoch', stopping: 'Fährt runter', building: 'Wird gebaut', error: 'Fehler', absent: 'Noch nicht gebaut' };
function mid() {
  const j = S.job, p = state();
  if (!p) return part('mid', '');
  if (j && (!j.done || U.saw === j.id)) return part('mid', jobView(j));
  if (p === 'recover') return part('mid', h`<p class="none">${S.play.reason || 'Es sind noch Reste der letzten Session da.'}</p><button class="pill" data-act="recover">Aufräumen</button>`);
  // While it comes up there is time to choose, and what is chosen then waits for it.
  part('mid', ['idle', 'starting'].includes(p) ? startView() : p === 'running' ? runView() : h`<div class="slide" style="margin:12px auto"></div>`);
}
function modes() {
  const p = state(), own = S.gpu?.owner, run = p === 'running', idle = p === 'idle', vm = own === 'vm', free = (idle || run) && !busy() && !S.gpu?.moving && U.link === 'on';
  const m = (k, to, name, text, mine, can, cls = '') => h`<button class="m ${k}${mine && ' mine'}${cls}" data-key="${k}" data-hold="mode:${to}" data-own="${k}"${!(can && free) && h` disabled`}><i></i><b>${name}</b><small>${text}</small></button>`;
  const ki = idle && (own === 'ki' || own === 'frei');
  part('modes', [
    m('ki', 'frei', 'KI', ki ? (own === 'ki' ? 'aktiv' : 'bereit') : 'halten', ki, run || vm, own === 'frei' ? ' idle' : ''),
    m('polyseat', run ? 'frei' : 'polyseat', run ? 'Polyseat läuft' : p === 'starting' ? 'Startet' : p === 'stopping' ? 'Stoppt' : 'Polyseat', run ? 'halten zum Beenden' : idle ? 'halten zum Starten' : p === 'recover' ? 'erst aufräumen' : 'einen Moment', run || p === 'starting', true),
    S.host?.vm && m('vm', 'vm', 'VM', vm ? 'aktiv' : 'halten', vm, !vm),
  ]);
}

/* Thin lines tie each number to the part of the picture that shows it. */
let remeasure = () => {};
(() => {
  const hero = $('.hero'), lead = $('.lead'), box = ['.tl', '.tr', '.bl', '.bm', '.br'].map(c => $(c, hero));
  const spots = [[-1.4, 0.7, -1.4], [1.6, 0.8, -1.6], [-1.9, 0.2, 4.86], [1.12, 0.26, 3.72], [Chip.cpu.x + 0.4, 0.4, Chip.cpu.z + 0.5]];
  lead.innerHTML = '<path/><circle r="2.5"/>'.repeat(5); const paths = $$('path', lead), dots = $$('circle', lead);
  let at = null; remeasure = () => { at = null; }; new ResizeObserver(remeasure).observe(hero); document.fonts.ready.then(remeasure);
  const low = () => matchMedia('(min-width: 640px) and (max-height: 519px)').matches || matchMedia('(device-posture: folded) and (orientation: landscape) and (min-width: 700px)').matches;
  let flat = low(); addEventListener('resize', () => { flat = low(); at = null; });
  Chip.mount($('canvas', hero), {
    room: (w, h) => flat ? [w * 0.2, 10, w * 0.2, 88] : [4, 26, 4, Math.min(44, h * 0.1)],
    after: v => {
      at ||= box.map(l => ({ l: l.offsetLeft, r: l.offsetLeft + l.offsetWidth, t: l.offsetTop, b: l.offsetTop + l.offsetHeight }));
      spots.forEach(([x, y, z], i) => {
        const [px, py] = Chip.project(v, x, y, z), b = at[i], left = i !== 1 && i !== 4, above = i < 2 || i === 2 && (b.t + b.b) / 2 < py, ly = above ? b.b + 8 : b.t - 9, e = left ? b.l : b.r, dir = left ? 1 : -1;
        // The line of the memory goes up past the power, and not through it.
        const past = i === 3 ? Math.min(px, at[2].r + 7) : -1e9, knee = Math.max(past, e + dir * clamp((px - e) * dir * 0.75, 0, Math.max(26, (b.r - b.l) * 0.8)));
        paths[i].setAttribute('d', `M${px.toFixed(1)} ${py.toFixed(1)}L${knee.toFixed(1)} ${ly}H${e}`); dots[i].setAttribute('cx', px.toFixed(1)); dots[i].setAttribute('cy', py.toFixed(1));
      });
    },
  });
})();

// ------------------------------------------------------------------ seats
const NAMES = { steam: 'Steam', steamwebhelper: 'Steam', firefox: 'Firefox', 'org.mozilla.firefox': 'Firefox', lutris: 'Lutris', 'net.lutris.lutris': 'Lutris', heroic: 'Heroic', foot: 'Terminal', kitty: 'Terminal' };
const named = (s, w) => NAMES[w.a.toLowerCase()] || (w.g != null && entry(s, w.g)?.n) || w.t || w.a || 'Fenster';
/* The windows, the one in front first, then in the order they were last there. */
function stackOf(s) {
  const ids = s.windows.map(w => w.id), had = (U.order[s.n] || []).filter(i => ids.includes(i)), want = U.want?.seat === s.n && U.want.until > Date.now() && ids.includes(U.want.id) ? U.want.id : null;
  const front = want ?? (s.windows.find(w => w.f) || s.windows.find(w => w.v))?.id, list = [...had, ...ids.filter(i => !had.includes(i))];
  U.order[s.n] = front == null ? list : [front, ...list.filter(i => i !== front)];
  return U.order[s.n].map(i => s.windows.find(w => w.id === i)).slice(0, 5);
}
function restView(s) {
  if (!s) return h`<b>Kein Seat eingerichtet</b>`;
  if (s.busy || ['starting', 'stopping', 'building'].includes(s.state)) return h`<b>${LONG[s.state] || s.busy || 'Einen Moment'}</b><small>${s.pct != null && `${s.pct} %`}</small><div class="slide"></div>`;
  if (s.state === 'absent') return h`<b>${s.label} ist noch nicht gebaut</b><small>Das geht in Unraid auf der Seite von Polyseat.</small>`;
  if (s.state === 'error') return h`<b>${s.label} hat einen Fehler</b><small>${s.error}</small><button class="pill" data-hold="seaton:${s.n}"><i></i><span>Noch mal starten</span></button>`;
  if (state() === 'running') return h`<b>${s.label} ist aus</b><button class="pill" data-hold="seaton:${s.n}"${busy() && h` disabled`}><i></i><span>Starten</span></button>`;
  return h`<b>${s.label} ist aus</b><small>Such dir ein Spiel aus und schick es auf ein Gerät. Polyseat startet dann mit.</small><button class="pill" data-act="view" data-v="games">Spiele ansehen</button>`;
}
function seatsPage() {
  const s = seat(), v = view(), up = on(s), can = up && !busy(); $('.app').dataset.view = v;
  part('duo', seats().map(x => h`<button data-act="seat" data-v="${x.n}" aria-pressed="${x === s}"><h1>${x.label}</h1></button>`));
  if (!s) { part('stack', h`<div class="rest">${restView()}</div>`); return; }
  const w = where(s);
  part('ssub', up ? h`${w[0].toUpperCase() + w.slice(1)}${s.mem != null && `, ${de(s.mem, 1)}\u00a0GB RAM`}` : LONG[s.state] || (s.updates > 0 ? `Aus, ${s.updates} Updates warten` : 'Aus'));
  part('views', [['win', 'windows', 'Fenster'], ['games', 'grid', 'Spiele'], ['pad', 'touch', 'Touchpad'], ['fps', 'gauge', 'FPS']].map(([k, c, n]) => h`<button data-act="view" data-v="${k}" aria-pressed="${v === k}">${ic(c, 19)}<span>${n}</span></button>`));
  if (v === 'win') {
    const list = up ? stackOf(s) : [], shown = list.length ? list : up ? [{ id: 0, t: 'Desktop', a: '', g: null }] : [];
    // The order in the page stays, only the numbers change: a moved element would jump instead of gliding.
    const byId = shown.map((x, i) => [x, i]).sort((a, b) => a[0].id - b[0].id);
    part('stack', h`${byId.map(([x, i]) => { const n = named(s, x), e = x.g != null && entry(s, x.g), shot = Live.pics.get(`${s.n}/${x.id}`); return h`<div class="win${!i && ' first'}" role="button" tabindex="0" data-key="${s.n}-${x.id}" data-win="${x.id}" style="--i:${i};--n:${shown.length - 1};z-index:${20 - i}" aria-label="${i ? `${n} nach vorne holen` : `${n}, vorne, groß ansehen`}"><div><b>${n}</b>${x.id !== 0 && h`<button class="x" data-act="shut" data-v="${x.id}" aria-label="${n} schließen">${ic('close', 17)}</button>`}</div>${shot ? h`<span class="pic"><img class="shot" src="${shot}" alt=""></span>` : cover(s, e || { n, art: '' })}</div>`; })}${!up && h`<div class="rest" data-key="rest">${restView(s)}</div>`}`);
  }
  if (v === 'games') { const run = s.game?.g ?? entryOf(s)?.id; part('wall', games(s).length ? games(s).map(g => h`<button data-key="${s.n}-${g.id}" data-act="pick" data-v="${g.id}" class="${up && g.id === run && 'on'}">${cover(s, g)}<span>${g.n}</span></button>`) : h`<p class="none" style="grid-column:1/-1">Hier ist noch kein Spiel eingetragen.</p>`); }
  if (v === 'fps') fpsView(s);
  const list = near(s, 4).sort((a, b) => a.id < b.id ? -1 : 1);
  part('to', list.length ? h`<h2${!up && h` class="wide"`}>${up ? 'Bild auf' : 'Zum Starten gedrückt halten'}</h2><div class="seg">${list.map(d => h`<button data-key="${d.id}" ${up ? moves(d.id, s.n) : begins(d.id, s.n)} aria-pressed="${up && s.streams.includes(d.id)}" class="${!d.seats.includes(s.n) && 'far'}"${(busy() || s.state === 'absent') && h` disabled`}>${!up && h`<i></i>`}${ic(d.kind, 19)}<span>${d.n}</span></button>`)}</div>${up && s.streams.length > 0 && h`<button class="end" data-act="leave" data-v="${s.n}" aria-label="Bild beenden"${busy() && h` disabled`}>${ic('close', 19)}</button>`}` : '');
  const hold = (k, i, t) => h`<button data-key="${k}" data-hold="${k}:${s.n}"${!(can && (k !== 'kill' || s.game)) && h` disabled`}><i></i>${ic(i)}<span>${t}<small>halten</small></span></button>`, tap = (k, i, t, sub, no) => h`<button data-key="${k}" data-act="${k}" data-v="${s.n}"${(!can || no) && h` disabled`}>${ic(i)}<span>${t}${sub && h`<small>${sub}</small>`}</span></button>`;
  part('acts', v !== 'win' ? '' : [hold('kill', 'stop', 'Spiel beenden'), hold('restart', 'restart', 'Seat neu starten'), tap('steam', 'loop', 'Steam neu laden', '', !!s.game), hold('off', 'power', 'Seat ausschalten'), tap('fit', 'fit', 'Bild anpassen', '', !s.streams.length), tap('update', 'up', 'Aktualisieren', !(s.updates > 0) ? 'alles aktuell' : s.game || s.streams.length ? 'nach dem Spielen' : `${s.updates} Updates`, !(s.updates > 0) || s.game || s.streams.length)]);
}
async function front(id) {
  const s = seat(); if (!s || U.order[s.n]?.[0] === id) return;
  U.want = { seat: s.n, id, until: Date.now() + 2500 }; buzz(15); paint();
  if (!await api('focus', { seat: s.n, id })) { U.want = null; paint(); }
}
/* A window behind the others comes forward by a tap, or by pulling it down over the front one. */
(() => {
  const box = $('.stack'); let w = null, y0 = 0, dy = 0;
  const lift = b => { b.style.setProperty('--dy', '0px'); b.classList.add('lift'); setTimeout(() => { b.classList.remove('lift'); front(+b.dataset.win); }, calm.matches ? 0 : 150); };
  box.addEventListener('pointerdown', e => { const b = e.target.closest('.win'); if (!b || b.classList.contains('first') || e.target.closest('.x')) return; w = b; y0 = e.clientY; dy = 0; b.classList.add('drag'); });
  addEventListener('pointermove', e => { if (w) { dy = clamp(e.clientY - y0, -24, 190); w.style.setProperty('--dy', dy + 'px'); } });
  addEventListener('pointerup', () => { if (!w) return; const b = w; w = null; b.classList.remove('drag'); if (Math.abs(dy) < 8 || dy > 46) lift(b); else b.style.setProperty('--dy', '0px'); });
  addEventListener('pointercancel', () => { if (w) { w.classList.remove('drag'); w.style.setProperty('--dy', '0px'); w = null; } });
  box.addEventListener('click', e => { const b = e.target.closest('.win.first'); if (b && !e.target.closest('.x')) Live.big(); });
  box.addEventListener('keydown', e => { const b = e.target.closest('.win'); if (b && e.target === b && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); if (b.classList.contains('first')) Live.big(); else front(+b.dataset.win); } });
})();

// ------------------------------------------------------------------ devices
/* The service says this about a device that does not tell its name. */
const NEW = 'Ein neues Gerät';
/* And that is what it calls one that was paired without a name: Moonlight always says "roth" then. */
const NAMELESS = 'Unbenannt';
const INPUTS = { keyboard: ['keys', 'Tastatur'], mouse: ['mouse', 'Maus'], controller: ['pad', 'Controller'] };
const BY = { hand: 'Moonlight öffnest du dort selbst', adb: 'Das Board öffnet Moonlight dort', helper: 'Das Board öffnet Moonlight dort', home: 'Home Assistant öffnet Moonlight dort' };
/* One line about how Moonlight gets opened there. A helper sleeps with its device, and that is nothing to worry about. */
const stands = d => d.n === NAMELESS ? 'Tipp es an und gib ihm einen Namen' : d.by === 'hand' || d.ready && !d.helper?.todo.length ? BY[d.by] : d.helper?.todo.length ? 'Dem Helfer dort fehlt noch etwas' : d.helper ? 'Schläft gerade oder ist aus' : 'Einrichtung noch nicht fertig';
function geraete() {
  const list = S.pair || [], p = list.find(x => x.id === U.pick) || list[0], s = p && seats().find(x => x.n === p.seat);
  const pairing = p ? h`<h1>Koppeln</h1><p class="sub">${p.name} möchte zu ${s?.label || p.seat}. Tipp die PIN ein, die Moonlight dort zeigt.</p>
      <input data-keep data-key="n${p.id}" class="pname" aria-label="Name des Geräts" placeholder="Name, zum Beispiel Shield" maxlength="40" value="${p.name === NEW ? '' : p.name}">
      <div class="pin${U.pairing && ' wait'}" aria-label="${U.pin.length} von 4 Ziffern">${[0, 1, 2, 3].map(i => h`<b class="${i === U.pin.length && 'cur'}">${U.pin[i] || ''}</b>`)}</div>
      <div class="keys">${['1', '2', '3', '4', '5', '6', '7', '8', '9', 'no', '0', 'x'].map(k => k === 'no' ? h`<button data-act="discard" style="font-size:15px"${U.pairing && h` disabled`}>Ablehnen</button>` : h`<button data-act="key" data-v="${k}"${k === 'x' && h` aria-label="Löschen"`}${U.pairing && h` disabled`}>${k === 'x' ? ic('back', 26) : k}</button>`)}</div>`
    : h`<h1>Geräte</h1><div class="how">${ic('link')}<span>Neues Gerät? Öffne dort <b>Moonlight</b> und wähle einen Seat. Die PIN tippst du dann hier ein.${state() !== 'running' && ' Dafür muss Polyseat laufen.'}</span></div>`;
  const pads = seats().flatMap(x => x.pads.map(p => h`<li><div class="line2">${ic(INPUTS[p.kind][0])}<span><b>${p.n}</b><small>${INPUTS[p.kind][1]}</small></span><div class="dots" aria-label="gehört zu ${x.label}">${dots([x.n])}</div></div></li>`));
  part('geraete', h`${pairing}${p && h`<h2 style="margin-top:6px">Geräte</h2>`}<ul class="list">${(S.devices || []).map(d => h`<li data-key="${d.id}"><button data-act="sheet" data-v="device" data-id="${d.id}">${ic(d.kind)}<span><b>${d.n}</b><small>${stands(d)}</small></span><div class="dots" aria-label="gekoppelt mit ${d.seats.length || 'keinem'} Seat">${dots(d.seats)}</div></button></li>`)}</ul>${!(S.devices || []).length && h`<p class="none">Sobald ein Gerät gekoppelt ist, steht es hier.</p>`}${pads.length > 0 && h`<h2>Am Server angeschlossen</h2><ul class="list">${pads}</ul>`}`);
}
const dots = mine => seats().map(s => h`<i class="${mine.includes(s.n) && 'yes'}">${num(s)}</i>`);
async function key(k) {
  const list = S.pair || [], p = list.find(x => x.id === U.pick) || list[0]; if (!p || U.pairing) return;
  U.pin = k === 'x' ? U.pin.slice(0, -1) : (U.pin + k).slice(0, 4); buzz(8); paint();
  if (U.pin.length < 4) return;
  const name = $('.pname')?.value.trim() || (p.name === NEW ? 'Neues Gerät' : p.name); U.pairing = true; paint();
  const r = await api('pair', { seat: p.seat, pin: U.pin, name }); U.pairing = false; U.pin = '';
  if (r) { S.pair = (S.pair || []).filter(x => x !== p); buzz([15, 50, 15]); toast(`${name} ist gekoppelt`); } paint();
}

// ------------------------------------------------------------------ system
const CHARTS = { temp: ['Temperatur', '°C', 'gt', 'ct', 25, 95], load: ['Last', '%', 'gl', 'cl', 0, 100], ram: ['RAM frei', 'GB', 'rf', null, 0, 0] };
function chart() {
  const [, unit, a, b, lo] = CHARTS[U.chart], hist = S.hist || {}, W = 372, H = 104, floor = S.mem?.floor?.[0] ?? 4, hi = CHARTS[U.chart][5] || Math.max(16, Math.ceil(Math.max(0, ...(hist.rf || []).filter(x => x != null)) / 8) * 8);
  const y = v => (H - (clamp(v, lo, hi) - lo) / (hi - lo) * H).toFixed(1), line = (list, cls) => {
    let d = '', pen = false; (list || []).forEach((v, i) => { if (v == null) { pen = false; return; } d += `${pen ? 'L' : 'M'}${((i + 60 - list.length) / 59 * W).toFixed(1)} ${y(v)}`; pen = true; });
    return d && h`<path class="${cls}" d="${d}${/L/.test(d) ? '' : 'h1'}"/>`;
  };
  const marks = U.chart === 'temp' ? [40, 60, 80] : U.chart === 'load' ? [0, 50, 100] : [0, hi / 2, hi];
  return h`<h2>Letzte Stunde <span class="mini" role="group">${Object.entries(CHARTS).map(([k, c]) => h`<button data-act="chart" data-v="${k}" aria-pressed="${U.chart === k}">${k === 'ram' ? 'RAM' : c[0]}</button>`)}</span></h2>
    <div class="chart" data-chart><svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="none" role="img" aria-label="${CHARTS[U.chart][0]} der letzten Stunde">${marks.map(m => h`<path class="g" d="M0 ${y(m)}H${W}"/>`)}${U.chart === 'ram' && h`<path class="f" d="M0 ${y(floor)}H${W}"/>`}${b && line(hist[b], 'b')}${line(hist[a], 'a')}</svg>${marks.filter(m => m > 0).map(m => h`<em style="top:${y(m)}px">${de(m)} ${unit}</em>`)}<span class="tip" data-keep></span>
    <div class="key">${b ? h`<span style="--c:var(--own)">GPU</span><span style="--c:var(--ivory)">CPU</span>` : h`<span style="--c:var(--own)">frei</span><span style="--c:var(--bad)">bei ${de(floor)} GB endet die Session</span>`}</div></div>`;
}
document.addEventListener('pointermove', e => {
  const c = e.target.closest?.('[data-chart]'); $$('[data-chart].on').forEach(x => x !== c && x.classList.remove('on')); if (!c) return;
  const r = $('svg', c).getBoundingClientRect(), i = Math.round(clamp((e.clientX - r.left) / r.width) * 59), [, unit, a, b] = CHARTS[U.chart], H = S.hist || {}, at = k => H[k]?.[i - 60 + H[k].length], ago = Math.round((now() - (H.at || now())) / 60) + 59 - i;
  c.style.setProperty('--x', i / 59); c.classList.add('on');
  $('.tip', c).textContent = `${b ? `GPU ${at(a) ?? '–'}, CPU ${at(b) ?? '–'}` : at(a) == null ? '–' : de(at(a), 1)} ${unit} ${ago > 0 ? `vor ${ago} min` : 'jetzt'}`;
});
document.addEventListener('pointerup', () => setTimeout(() => $$('[data-chart].on').forEach(x => x.classList.remove('on')), 1500));
const flip = (on, act, v, t, sub) => h`<button class="sw" role="switch" aria-checked="${!!on}" data-act="${act}" data-v="${v}"><span>${t}${sub && h`<small>${sub}</small>`}</span><i></i></button>`;
const NOTIFY = [['pair', 'Ein Gerät möchte koppeln'], ['ram', 'RAM oder Platz wird knapp'], ['end', 'Session oder Seat endet bald', '5 bis 15 Minuten vorher'], ['ready', 'Etwas ist fertig oder braucht dich', 'wenn das Board gerade zu ist'], ['report', 'So lief dein Spiel', 'nach mehr als 5 Minuten'], ['broken', 'Eine Session ist abgebrochen']];
/* This device, as the service knows it. */
const myself = () => S.set?.keys?.find(k => k.id === U.me), date = t => new Date(t * 1000).toLocaleDateString('de-DE', { day: 'numeric', month: 'long' });
const seen = k => now() - k.seen < 1200 ? 'gerade da' : `zuletzt ${date(k.seen) === date(now()) ? 'heute' : `am ${date(k.seen)}`}`;
function system() {
  const c = S.cpu, m = S.mem, i = S.host || {}, n = S.set?.notify || {}, mine = myself()?.notify, bars = (from, to) => c.t.slice(from, to).map(x => h`<i style="--w:${x / 100}"></i>`), top = S.top || [], most = top[0]?.v || 1;
  const rule = (k, t, sub, b) => h`<li data-key="${k}${t}"><div class="line2"><span><b>${t}</b><small>${sub}</small></span>${b}</div></li>`, own = [...(S.set?.quiet || []).map(q => rule('q', high(q.n), `bekommt höchstens ${kerne(q.cores)}, solange du spielst`, h`<button class="pill quiet" data-act="free" data-v="${q.n}">Freigeben</button>`)), ...(S.set?.limits || []).map(l => rule('l', l.n, `höchstens ${l.fps}\u00a0FPS`, h`<button class="pill quiet" data-act="limit" data-n="${l.n}" data-v="0">Aufheben</button>`))];
  part('system', h`<h1>${i.name || 'System'}</h1><p class="sub">${[i.cpu, m && `${de(m.total)} GB RAM`, i.gpu, i.unraid && `Unraid ${i.unraid}`].filter(Boolean).join(', ')}</p>
    ${c && h`<h2>CPU <span><b>${c.load}</b> %${c.temp != null && h`, <b>${c.temp}</b> °C`}${c.watt != null && h`, <b>${c.watt}</b> W`}${c.mhz && h`, <b>${de(c.mhz / 1000, 1)}</b> GHz`}</span></h2>
    ${c.p > 0 && c.p < c.t.length ? h`<div class="cpu" style="grid-template-columns:${c.p}fr ${c.t.length - c.p}fr"><div><div class="thr p">${bars(0, c.p)}</div><small>${c.p} Threads auf ${c.p / 2} P-Kernen</small></div><div><div class="thr">${bars(c.p)}</div><small>${c.t.length - c.p} E-Kerne</small></div></div>` : h`<div class="thr p">${bars(0)}</div>`}`}
    ${S.gpu?.who && h`<h2>GPU <span>${S.gpu.owner === 'ki' ? 'rechnet für ' : ''}<b>${S.gpu.who}</b></span></h2>`}
    ${m && h`<h2>RAM <span><b>${de(m.free, 1)}</b> GB frei</span></h2>
    <div class="ram" role="img" aria-label="${m.parts.map(p => `${p.n} ${de(p.v, 1)} GB`).join(', ')}, frei ${de(m.free, 1)} GB">${m.parts.map(p => h`<i class="c-${p.k}" style="flex-grow:${p.v}"></i>`)}<i class="free" style="flex-grow:${m.free}"></i><u style="--at:${(m.floor[0] / m.total).toFixed(3)}"></u></div>
    <ul class="leg">${m.parts.map(p => h`<li class="c-${p.k}">${p.n} <b>${de(p.v, 1)}</b></li>`)}</ul>
    <p class="note2">Fällt der freie RAM unter ${de(m.floor[0])} GB (Strichlinie), beendet Polyseat die Session. Das Board warnt ab ${de(m.warn, 1)} GB.</p>`}
    ${top.length > 0 && h`<h2>Am meisten RAM</h2><ul class="eat">${top.map(({ n: t, v }) => h`<li><span>${t}</span><div><i style="width:${v / most * 100}%"></i></div><b>${de(v, 1)} GB</b></li>`)}</ul>`}
    ${chart()}
    ${S.pools?.length > 0 && h`<h2>Speicher</h2><ul class="pools">${S.pools.map(p => h`<li class="${p.used / p.size > 0.93 && 'full'}"><span>${p.n}</span><div><i style="width:${p.used / p.size * 100}%"></i></div><b>${p.size - p.used > 1500 ? `${de((p.size - p.used) / 1000, 1)} TB` : `${de(p.size - p.used)} GB`} frei${p.temp != null && `, ${p.temp} °C`}</b></li>`)}</ul>${S.pools[0].n === 'Seats' && h`<p class="note2">Für die Seats müssen 8 GB frei bleiben, sonst bricht eine Session ab.</p>`}`}
    <h2>Beim Spielen</h2><div>${flip(S.set?.first, 'first', '', 'Vorfahrt für Spiele', S.calm?.first ? 'gilt gerade' : 'ist der Prozessor voll, warten Container und Builds')}${flip(S.set?.fps, 'fps', '', 'FPS messen', 'im Spiel ist davon nichts zu sehen')}${S.set?.fps && flip(S.set.shots, 'shots', '', 'Ruckler fotografieren', 'die Bilder bleiben auf dem Server')}</div>
    ${own.length > 0 && h`<ul class="list">${own}</ul>`}
    <h2>Meldungen</h2><div>${flip(mine, 'phone', '', 'Auf diesem Gerät', !('PushManager' in window) ? 'Dieser Browser kann das nicht' : mine ? 'angemeldet' : 'einmal einschalten und erlauben')}${NOTIFY.map(([k, t, sub]) => [flip(n[k], 'notify', k, t, k === 'ram' ? `unter ${de(n.ram_gb || 7, n.ram_gb % 1 ? 1 : 0)} GB RAM oder 12 GB Platz, solange Polyseat läuft` : sub), k === 'ram' && n.ram && h`<input type="range" data-act="ramgb" min="4.5" max="24" step="0.5" value="${n.ram_gb || 7}" aria-label="Warnen ab so viel freiem RAM">`])}</div>
    ${mine && h`<button class="pill quiet" data-act="pushtest">Testmeldung schicken</button>`}
    <h2>Wer das Board benutzen darf</h2><ul class="list">${(S.set?.keys || []).map(k => h`<li data-key="${k.id}"><button data-act="sheet" data-v="key" data-id="${k.id}">${ic(k.helper ? 'laptop' : 'touch')}<span><b>${k.name}</b><small>${k.id === U.me ? 'dieses Gerät' : seen(k)}${k.notify && ', bekommt Meldungen'}</small></span>${ic('go')}</button></li>`)}</ul><button class="pill quiet" data-act="invite">Weiteres Gerät verbinden</button>
    <h2>Board</h2><div>${flip(keep.awake, 'awake', '', 'Bildschirm anlassen', 'solange das Board offen ist')}<button class="sw" data-act="sheet" data-v="home"><span>Home Assistant<small>${S.set?.home?.set ? 'verbunden, öffnet Moonlight auf dem Tablet' : 'kann Moonlight auf dem Tablet öffnen'}</small></span>${ic('go')}</button>${U.install && h`<button class="sw" data-act="install"><span>Als App installieren<small>mit eigenem Symbol und ohne Browserleiste</small></span>${ic('go')}</button>`}</div>
    <p class="note2">Board ${i.version || ''}</p>`);
}

// ------------------------------------------------------------------ sheets
/* A code for another device, to scan or to type there. */
const scan = x => h`<p>Scan das mit der Kamera des anderen Geräts. Oder öffne dort <b>${x.short}</b> im Browser und tipp den Code ein.</p><svg class="qr" shape-rendering="crispEdges" viewBox="-3 -3 ${x.qr.size + 6} ${x.qr.size + 6}" role="img" aria-label="QR-Code mit der Adresse"><path d="${x.qr.path}"/></svg><p class="code">${x.code}</p>`;
/* The way to a helper, and once there is one, how it is doing. */
function helperWay(d, x, kind) {
  const it = d.helper, todo = it?.todo || [], steps = (...list) => h`<ol class="steps">${list.map(t => h`<li><span>${t}</span></li>`)}</ol>`;
  if (x.code) return h`${scan(x)}<p class="note2">Gilt bis ${clock(x.until)} und nur für den Helfer: eine kleine App, die dort Moonlight öffnet und sonst nichts darf.</p>`;
  if (it && !x.line) return h`<p class="res${todo.length > 0 && ' bad'}">${todo.length ? 'Dem Helfer fehlt dort noch etwas.' : d.ready ? `Der Helfer meldet sich${it.n && `: ${it.n}`}.` : 'Der Helfer ist eingerichtet, aber das Gerät schläft oder ist aus. Er meldet sich von selbst, sobald es aufwacht.'}</p>${todo.length > 0 && steps(...todo)}<button class="pill quiet" data-act="${kind === 'tablet' ? 'scan' : 'line'}">Neu einrichten</button>`;
  const first = `Am ${d.n} Moonlight einmal von Hand mit dem Seat koppeln, falls noch nicht geschehen.`;
  if (kind === 'tablet') return h`${steps(first, `Den Code zeigen und mit dem ${d.n} scannen.`, 'Dort die App laden und verbinden. Sie sagt, was sie noch braucht.')}<button class="pill quiet" data-act="scan">Code zeigen</button>`;
  return h`${steps(first, `Dieses Board am ${d.n} im Browser öffnen. Wie man ein Gerät verbindet, steht unter System.`, 'Dort an dieser Stelle die Zeile holen und in PowerShell einfügen. Adminrechte braucht es nicht.')}${x.line ? h`<code>${x.line}</code><button class="pill quiet" data-act="copy" data-v="${x.line}">Kopieren</button><p class="note2">Gilt einmal und bis ${clock(x.until)}.</p>` : h`<button class="pill quiet" data-act="line">Zeile holen</button>`}`;
}
const SHEETS = {
  ask: x => {
    const list = x.ways.map((w, i) => h`<button class="pill" data-act="answer" data-v="${i}">${w.t}</button>`), many = list.length > 1, elsewhere = x.ways.some(w => w.with?.other);
    const no = h`<button class="pill quiet" data-act="answer" data-v="">${many || elsewhere ? 'Abbrechen' : 'Nein'}</button>`;
    return h`<h1>${elsewhere ? 'Läuft schon woanders' : many ? 'Welches Gerät?' : 'Wirklich?'}</h1><p>${x.text}</p>${many ? h`<div class="btns tall">${list}${no}</div>` : h`<div class="btns">${no}${list}</div>`}`;
  },
  sleep: () => h`<h1>Sleep-Timer</h1><p class="sub">${S.play?.sleep ? `Polyseat beendet sich um ${clock(S.play.sleep)}. Fünf Minuten vorher fragt das Handy, ob du noch wach bist.` : 'Danach beendet sich Polyseat, und die KI bekommt die GPU zurück.'}</p><div class="pair">${[30, 60, 90, 120].map(m => h`<button class="tile" data-act="sleep" data-v="${m}">${ic('moon')}<span>${m < 60 ? `${m} min` : `${de(m / 60, m % 60 ? 1 : 0)} h`}<small>bis ${clock(now() + m * 60)}</small></span></button>`)}</div>${S.play?.sleep && h`<button class="pill quiet" data-act="sleep" data-v="0">Timer ausschalten</button>`}`,
  game: x => {
    const s = seats().find(y => y.n === x.seat), g = entry(s, x.id); if (!g) return h`<p>Diesen Eintrag gibt es nicht mehr.</p>`;
    const here = on(s) ? s.streams.map(dev).filter(Boolean) : [], runs = on(s) && (s.game?.g ?? entryOf(s)?.id) === g.id, all = screens(s).filter(y => !here.includes(y)).sort((a, b) => (b.id === x.dev) - (a.id === x.dev));
    // What runs already only changes the screen.
    return h`<div class="top">${cover(s, g)}<div><h1>${g.n}</h1><p class="sub">${s.label}${on(s) && `, ${where(s)}`}</p></div></div>${here.length && !runs ? h`<button class="go main" data-hold="launch" data-seat="${s.n}" data-app="${g.id}"><i></i>${ic(here[0].kind, 20)}<span>Am ${both(here.map(d => d.n))}<small>${KEEP}</small></span></button>` : ''}${all.length > 0 && h`<h2>${runs ? 'Bild auf' : here.length ? 'Oder woanders' : 'Zum Starten gedrückt halten'}</h2>`}<div class="ways">${all.map(y => h`<button data-key="${y.id}" ${runs ? moves(y.id, s.n, g.id) : begins(y.id, s.n, g.id)}>${!runs && h`<i></i>`}${ic(y.kind)}<span>${onto(y)}<small>${!y.seats.includes(s.n) ? `noch nicht mit ${s.label} gekoppelt` : BY[y.by]}</small></span></button>`)}</div>${!screens(s).length && sendRow(s, g)}`;
  },
  device: x => {
    const d = dev(x.id); if (!d) return h`<p>Dieses Gerät gibt es nicht mehr.</p>`;
    const by = x.by ?? d.by, kind = x.kind ?? d.kind;
    const way = (k, i, t, sub) => h`<button data-act="way" data-v="${k}" aria-pressed="${by === k}">${ic(i)}<span>${t}<small>${sub}</small></span></button>`;
    return h`<h1>${d.n}</h1><label>Name<input data-keep class="f-name" maxlength="30" value="${d.n === NAMELESS ? '' : d.n}" placeholder="zum Beispiel Surface"></label>${d.n === NAMELESS && h`<p class="note2">Beim Koppeln hat ihm niemand einen Namen gegeben. Steht es hier schon unter einem anderen, nimm denselben, dann wird eins daraus.</p>`}
      <div class="seg" role="group" aria-label="Art">${[['tv', 'Fernseher'], ['tablet', 'Tablet'], ['laptop', 'Laptop'], ['pc', 'PC']].map(([k, t]) => h`<button data-act="kind" data-v="${k}" aria-pressed="${kind === k}" aria-label="${t}">${ic(k)}</button>`)}</div>
      <h2>Wer öffnet dort Moonlight?</h2><div class="ways">${way('hand', 'touch', 'Du selbst', 'Das Board startet das Spiel und sagt Bescheid, wenn es losgeht')}${kind === 'tv' || by === 'adb' ? way('adb', 'tv', 'Das Board, über ADB', 'für Shield und Android TV') : ''}${kind !== 'tv' || by === 'helper' ? way('helper', kind, 'Das Board, mit einem Helfer', kind === 'tablet' ? 'eine kleine App auf dem Android-Tablet' : 'ein kleines Skript auf dem Windows-Gerät') : ''}${kind === 'tablet' || by === 'home' ? way('home', 'home', 'Home Assistant', 'für Android-Tablets mit der App von Home Assistant') : ''}</div>
      ${by === 'adb' && h`<label>Adresse im Heimnetz<input data-keep data-key="addr" class="f-addr" inputmode="decimal" placeholder="192.168.0.20:5555" value="${d.addr}"></label><ol class="steps"><li><span>Moonlight oder Artemis dort einmal von Hand mit dem Seat koppeln, falls noch nicht geschehen. Das Board nimmt die App, die den Seat kennt.</span></li><li><span>Am Fernseher in den Entwickleroptionen »Netzwerk-Debugging« einschalten.</span></li><li><span>Hier speichern und testen. Der Fernseher fragt dann einmal, ob er dem Board vertraut. Setz den Haken bei »Immer zulassen«.</span></li></ol>`}
      ${by === 'helper' && helperWay(d, x, kind)}
      ${by === 'home' && (S.set?.home?.set ? h`<label>Gerät in Home Assistant<select data-keep data-key="svc${(x.services || []).length}" class="f-service">${(x.services || (d.service ? [d.service] : [])).map(v => h`<option value="${v}"${v === d.service && h` selected`}>${v.replace(/^notify\.mobile_app_|^mobile_app_/, '')}</option>`)}</select></label><p class="note2">In der App von Home Assistant auf dem Tablet muss »Über anderen Apps einblenden« erlaubt sein, sonst darf sie Moonlight nicht öffnen.</p>` : h`<p class="res">Home Assistant ist noch nicht verbunden.</p><button class="pill quiet" data-act="sheet" data-v="home">Verbinden</button>`)}
      ${x.res && h`<p class="res${x.bad && ' bad'}" role="status">${x.res}</p>`}
      <div class="btns"><button class="pill quiet" data-act="test"${(x.wait || by === 'hand') && h` disabled`}>${x.wait ? 'Einen Moment' : 'Testen'}</button><button class="pill" data-act="savedev"${x.wait && h` disabled`}>Speichern</button></div>
      <h2>Gekoppelt als</h2><ul class="list">${seats().flatMap(s => (S.games?.[s.n]?.clients || []).filter(c => d.clients.includes(c.n)).map(c => h`<li><div class="line2"><span><b>${s.label}</b><small>${c.n}</small></span><button class="pill quiet" data-act="unpair" data-seat="${s.n}" data-v="${c.id}">Entkoppeln</button></div></li>`))}</ul>
      <button class="pill quiet" data-act="removedev">Vom Board nehmen</button>`;
  },
  key: x => {
    const k = (S.set?.keys || []).find(y => y.id === x.id); if (!k) return h`<p>Dieses Gerät ist nicht mehr verbunden.</p>`;
    return h`<h1>${k.name}</h1><p class="sub">${k.id === U.me && 'Das ist dieses Gerät. '}Verbunden seit ${date(k.added)}${k.id !== U.me && `, ${seen(k)}`}.${k.helper && ' Es öffnet nur Moonlight, wenn das Board darum bittet.'}</p>${!k.helper && h`<label>Name<input data-keep class="f-key" maxlength="40" value="${k.name}"></label>`}<div class="btns"><button class="pill quiet" data-act="unkey">Trennen</button>${!k.helper && h`<button class="pill" data-act="savekey">Speichern</button>`}</div>`;
  },
  invite: x => h`<h1>Gerät verbinden</h1>${x.code ? h`${scan(x)}<p class="note2">Gilt für ein Gerät und bis ${clock(x.until)}. Es darf danach alles, was du hier auch darfst.</p>` : h`<div class="slide" style="margin:30px auto"></div>`}`,
  home: () => h`<h1>Home Assistant</h1><p class="sub">Damit öffnet das Board Moonlight auf einem Android-Gerät, auf dem die App von Home Assistant läuft.</p><label>Adresse<input data-keep class="f-url" inputmode="url" placeholder="http://192.168.0.10:8123" value="${S.set?.home?.url || ''}"></label><label>Langlebiges Zugriffstoken<input data-keep class="f-token" type="password" autocomplete="off" placeholder="${S.set?.home?.set ? 'gespeichert, leer lassen zum Behalten' : 'im Profil von Home Assistant erstellen'}"></label><div class="btns">${S.set?.home?.set && h`<button class="pill quiet" data-act="homeoff">Trennen</button>`}<button class="pill" data-act="savehome">Speichern</button></div>`,
};
/* It opens empty and is filled afterwards: the browser would put the focus into the first field, and the phone its
   keyboard over the sheet. */
function open(k, x = {}) { drop(U.sheet); U.sheet = { k, ...x }; delete memo.sheet; sheet.replaceChildren(); if (!sheet.open) sheet.showModal(); sheet.focus(); drawSheet(); sheet.scrollTop = 0; if (k === 'device') services(); }
function drawSheet() { if (U.sheet) part('sheet', SHEETS[U.sheet.k](U.sheet)); }
function shut() { if (sheet.open) sheet.close(); }
/* Pictures it has made for itself stay in memory until somebody says that they may go. */
const drop = x => x?.shots?.forEach(s => URL.revokeObjectURL(s.url));
sheet.addEventListener('close', () => { const x = U.sheet; U.sheet = null; drop(x); x?.done?.(false); });
sheet.addEventListener('click', e => { if (e.target === sheet) { const r = sheet.getBoundingClientRect(); if (e.clientY < r.top || e.clientY > r.bottom || e.clientX < r.left || e.clientX > r.right) shut(); } });
/* `ways` is what can be answered besides no: one word, or a list with what the service wants to hear for each. */
const ask = (text, ways = 'Ja') => new Promise(done => { if (U.sheet) { U.sheet.done?.(false); } open('ask', { text, ways: Array.isArray(ways) ? ways : [{ t: ways }], done }); });
async function services() { const x = U.sheet; if ((x.by ?? dev(x.id)?.by) !== 'home' || x.services || !S.set?.home?.set) return; x.services = []; const r = await api('home_services'); if (r && U.sheet === x) { x.services = r.services; paint(); } }

// ------------------------------------------------------------------ actions
async function go(device, s, app) {
  const st = seats().find(x => x.n === s); if (!st) return;
  buzz([20, 40, 60]); shut();
  keep.seat = s; keep.dev[s] = device; if (app) used(s, app); save();
  const r = await api('go', { device, seat: s, ...(app && { app }) });
  if (r) U.sent = { job: r.job, device, seat: s, app };
}
function used(s, app) { keep.app[s] = app; keep.used[s] = [app, ...(keep.used[s] || []).filter(x => x !== app)].slice(0, 8); save(); }
const said = async (name, args, text) => { const r = await api(name, args); if (r && text) { buzz(15); toast(text); } return r; };
function tab(t) {
  shut(); if (t === U.tab) return $(`.p-${t}`)?.scrollTo({ top: 0, behavior: 'smooth' });
  // One step back leads to the board, a second one out of the app.
  if (t === 'start' && history.state?.tab) return history.back();
  history[U.tab === 'start' ? 'pushState' : 'replaceState']({ tab: t }, ''); show(t);
}
function show(t) { U.tab = t; $('.app').dataset.tab = t; paint(); }
addEventListener('popstate', e => show(e.state?.tab || 'start'));
async function copy(t) { try { await navigator.clipboard.writeText(t); toast('Kopiert'); } catch { toast('Markiere den Text und kopiere ihn von Hand', true); } }

const ACTS = {
  tab: d => tab(d.v), seat: d => { keep.seat = d.v; U.view = null; save(); }, open: d => { keep.seat = d.v; U.view = null; save(); tab('seats'); }, view: d => { U.view = d.v; }, chart: d => { U.chart = d.v; },
  game: d => { keep.app[seat().n] = +d.v; save(); buzz(8); }, pick: d => open('game', { seat: seat().n, id: +d.v }), more: d => open('game', { seat: d.seat, id: +d.app }),
  go: d => go(d.dev, d.seat, +d.app || undefined), cancel: () => api('cancel'), dismiss: () => api('dismiss'),
  recover: () => api('play_recover'), extend: async d => { const r = await api('play_extend', { minutes: +d.v }); if (r) { buzz(15); toast(`Verlängert bis ${clock(r.until)}${r.last ? '. Länger als 24 Stunden läuft keine Session' : ''}`); } },
  sleep: async d => { shut(); const r = await api('sleep', { minutes: +d.v }); if (r) toast(r.sleep ? `Polyseat geht um ${clock(r.sleep)} schlafen` : 'Der Sleep-Timer ist aus'); },
  steam: d => said('steam_refresh', { seat: d.v }, 'Steam lädt neu'), fit: d => said('fit', { seat: d.v }, 'Das Bild passt sich an'),
  leave: async d => { const s = seats().find(x => x.n === d.v), one = dev(s.streams[0]); if (s.streams.length > 1 || await ask(`Das Bild ${one ? `am ${one.n}` : 'dort'} beenden?${s.game ? ` ${s.game.n} läuft weiter.` : ''}`, 'Bild beenden')) api('leave', { seat: s.n }); },
  update: async d => { const s = seats().find(x => x.n === d.v); if (await ask(`${s.label} aktualisiert ${s.updates} Programme. Das dauert ein paar Minuten, so lange sollte dort niemand spielen.`, 'Aktualisieren')) api('seat_update', { seat: d.v }); },
  shut: async d => { const s = seat(), w = s.windows.find(x => x.id === +d.v); if (w && await ask(`»${named(s, w)}« schließen? ${w.a === 'gamescope' ? 'Das beendet Steam auf diesem Seat, auch ein laufendes Spiel.' : 'Was dort nicht gespeichert ist, geht verloren.'}`, 'Schließen')) said('close_window', { seat: s.n, id: w.id }); },
  pairing: d => { U.pick = d.v; U.pin = ''; tab('geraete'); }, key: d => key(d.v), discard: () => { const p = (S.pair || []).find(x => x.id === U.pick) || S.pair?.[0]; U.pin = ''; if (p) said('pair_discard', { seat: p.seat, id: p.id }, 'Abgelehnt'); },
  sheet: d => open(d.v, { id: d.id }), answer: d => { const x = U.sheet; U.sheet = null; shut(); x?.done?.(d.v !== '' && x.ways[d.v]); },
  way: d => { U.sheet.by = d.v; U.sheet.res = ''; services(); }, kind: d => { Object.assign(U.sheet, { kind: d.v, code: '', line: '' }); }, copy: d => copy(d.v),
  savedev: () => saveDevice(true), test: async () => {
    const x = U.sheet; if (!await saveDevice(false)) return;
    x.wait = true; x.res = 'Das Board versucht es. Schau auch auf das Gerät, vielleicht fragt es dort nach.'; x.bad = false; paint();
    const r = await order('device_test', { id: x.id }).then(async q => [q.ok, await q.json()]).catch(() => [false, { error: 'Keine Verbindung zum Server' }]);
    x.wait = false; x.bad = !r[0]; x.res = r[0] ? r[1].text : r[1].error; paint();
  },
  removedev: async () => { const d = dev(U.sheet.id); if (d && await ask(`${d.n} vom Board nehmen? Gekoppelt bleibt es.`, 'Wegnehmen')) said('device_remove', { id: d.id }, `${d.n} ist weg`); },
  unpair: async d => { const s = seats().find(x => x.n === d.seat); if (await ask(`Von ${s.label} entkoppeln? Danach braucht das Gerät dort eine neue PIN.`, 'Entkoppeln')) said('unpair', { seat: d.seat, id: d.v }, 'Entkoppelt'); },
  savehome: async () => { const url = $('.f-url').value.trim(), t = $('.f-token').value.trim(); if (await api('settings', { home_url: url, ...(t && { home_token: t }) })) { shut(); toast('Gespeichert'); } }, homeoff: async () => { if (await api('settings', { home_url: '', home_token: '' })) { shut(); toast('Home Assistant ist getrennt'); } },
  notify: d => { const n = { ...S.set.notify }; n[d.v] = !n[d.v]; S.set.notify = n; api('settings', { notify: n }); }, pushtest: () => said('push_test', {}, 'Ist unterwegs'), phone: () => phone(),
  invite: async () => { open('invite'); const x = U.sheet, r = await api('invite'); if (U.sheet !== x) return; if (r) { Object.assign(x, r); paint(); } else shut(); },
  line: () => helper('helper_line'), scan: () => helper('helper_page'),
  savekey: async () => { if (await api('key_save', { id: U.sheet.id, name: $('.f-key').value })) { shut(); toast('Gespeichert'); } },
  unkey: async () => { const id = U.sheet.id, k = S.set.keys.find(x => x.id === id); if (k && await ask(`${id === U.me ? 'Dieses Gerät' : k.name} trennen? Danach braucht es einen neuen Code.`, 'Trennen')) said('key_remove', { id }, `${k.name} ist getrennt`); },
  awake: () => { keep.awake = !keep.awake; save(); awake(); }, install: async () => { const e = U.install; U.install = null; await e.prompt(); },
};
document.addEventListener('click', e => { const b = e.target.closest('[data-act]'); if (!b || b.disabled || b.type === 'range') return; ACTS[b.dataset.act]?.(b.dataset); paint(); });
document.addEventListener('change', e => { if (e.target.dataset.act === 'ramgb') { const n = { ...S.set.notify, ram_gb: +e.target.value }; S.set.notify = n; api('settings', { notify: n }); paint(); } });
async function saveDevice(close) {
  const x = U.sheet, d = dev(x.id); if (!d) return false;
  const name = $('.f-name').value.trim(), twin = name !== d.n && S.devices.find(y => y !== d && y.n.toLowerCase() === name.toLowerCase());
  if (twin) { if (await ask(`${twin.n} gibt es schon. Ist das dasselbe Gerät?`, 'Ja, dasselbe')) unite(twin, d); else toast('Dann braucht es einen anderen Namen', true); return false; }
  const r = await api('device_save', { id: d.id, name: $('.f-name').value, kind: x.kind ?? d.kind, clients: d.clients, by: x.by ?? d.by, addr: $('.f-addr')?.value.trim() || '', service: $('.f-service')?.value || '' });
  if (r && close) { shut(); toast('Gespeichert'); } return !!r;
}

/* What lets a helper in. There is only one for a device that is saved as having one. */
async function helper(what) { const x = U.sheet; if (!await saveDevice(false)) return; const r = await api(what, { id: x.id }); if (r && U.sheet === x) { Object.assign(x, r); paint(); requestAnimationFrame(() => $('.sheet .code, .sheet code')?.scrollIntoView({ block: 'center', behavior: 'smooth' })); } }

/* One device that was paired under two names. The entry that is set up stays, and the other one goes with its names. */
function unite(twin, d) {
  const [a, b] = twin.by === 'hand' && d.by !== 'hand' ? [d, twin] : [twin, d];
  return said('device_save', { id: a.id, name: twin.n, kind: a.kind, clients: [...a.clients, ...b.clients], by: a.by, addr: a.addr, service: a.service }, `${twin.n} steht jetzt nur noch einmal hier`);
}

/* Everything that starts something or costs somebody their game has to be held, not tapped. */
const HOLD = 850, HOLDS = {
  go: (_, d) => go(d.dev, d.seat, +d.app || undefined), seaton: s => said('seat_start', { seat: s }, 'Der Seat fährt hoch'), undo: async () => { await api('dismiss'); api('play_stop'); },
  launch: async (_, d) => { shut(); const g = entry(seats().find(s => s.n === d.seat), +d.app); if (await said('launch', { seat: d.seat, app: +d.app }, `${g?.n} startet`)) used(d.seat, +d.app); },
  mode: to => api('mode', { to }), kill: s => said('kill_game', { seat: s }, 'Das Spiel ist beendet'), restart: s => api('seat_restart', { seat: s }), off: s => said('seat_stop', { seat: s }, 'Der Seat fährt herunter'),
};
(() => {
  // When the finger came, how long it has rested as far as the page has seen it, and when it last looked.
  let el = null, id = null, t0 = 0, rests = 0, was = 0, raf = 0, up = -1e9;
  const drop = () => { const e = el; el = null; cancelAnimationFrame(raf); e?.classList.remove('held'); e?.style.removeProperty('--h'); if (e) Chip.set({ charge: 0 }); return e; };
  const end = done => {
    const e = drop(); if (!e) return; const [f, a] = e.dataset.hold.split(':');
    if (done) { buzz([30, 40, 60]); HOLDS[f](a, e.dataset); } else { e.classList.remove('nudge'); void e.offsetWidth; e.classList.add('nudge'); toast(['go', 'launch', 'seaton'].includes(f) ? 'Zum Starten gedrückt halten' : 'Gedrückt halten'); }
  };
  const run = () => {
    // What has gone from under the finger is not wanted any more.
    if (!el?.isConnected) return void drop();
    // A browser that was busy tells late that the finger has gone. What it has slept through does not count, or a tap would be a hold.
    const t = performance.now(); rests += Math.min(t - was, 100); was = t; const p = clamp(rests / HOLD); el.style.setProperty('--h', p.toFixed(3));
    if (el.dataset.own && state() !== 'running') Chip.set({ charge: p, chargeOwner: el.dataset.own });
    if (p >= 1) end(true); else raf = requestAnimationFrame(run);
  };
  const begin = e => { const b = e.target.closest('[data-hold]'); if (!b || b.disabled || el) return; el = b; id = e.pointerId; t0 = e.timeStamp; rests = 0; was = performance.now(); b.classList.remove('nudge'); b.classList.add('held'); buzz(10); run(); };
  document.addEventListener('pointerdown', e => { up = -1e9; if (e.button === 0) begin(e); });
  // Once it has gone, it is known exactly for how long it was there.
  addEventListener('pointerup', e => { if (e.pointerId !== id) return; id = null; up = performance.now(); end(el && e.timeStamp - t0 >= HOLD); });
  // Lifting the finger is a tap on whatever lies under it by then: "Doch nicht", once the start has begun.
  addEventListener('click', e => { if (performance.now() - up < 400) { e.preventDefault(); e.stopPropagation(); } }, true);
  // The finger was on its way elsewhere, down a list for example, or has slid off. That needs no word.
  for (const n of ['pointercancel', 'blur']) addEventListener(n, drop);
  addEventListener('pointermove', e => { if (!el || e.pointerId !== id) return; const r = el.getBoundingClientRect(), m = 16; if (e.clientX < r.left - m || e.clientX > r.right + m || e.clientY < r.top - m || e.clientY > r.bottom + m) drop(); });
  document.addEventListener('keydown', e => { if ((e.key === ' ' || e.key === 'Enter') && e.target.closest?.('[data-hold]')) { e.preventDefault(); if (!e.repeat) begin(e); } });
  document.addEventListener('keyup', e => end(el && e.timeStamp - t0 >= HOLD));
  document.addEventListener('contextmenu', e => { if (e.target.closest('.app, .sheet') && !e.target.closest('input, code, .code')) e.preventDefault(); });
})();

// ------------------------------------------------------------------ notifications, screen, installing
const worker = 'serviceWorker' in navigator ? navigator.serviceWorker.register('/sw.js').catch(e => { console.warn('no service worker:', e.message); return null; }) : Promise.resolve(null);
const bytes = t => Uint8Array.from(atob(t.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0));
async function phone() {
  const reg = await worker; if (!reg || !('PushManager' in window)) return toast('Dieser Browser kann keine Meldungen anzeigen', true);
  if (myself()?.notify) { await said('unsubscribe', {}, 'Dieses Gerät bekommt keine Meldungen mehr'); (await reg.pushManager.getSubscription())?.unsubscribe(); return; }
  if (await Notification.requestPermission() !== 'granted') return toast('Erlaube Meldungen in den Einstellungen des Browsers', true);
  try {
    // A subscription made for another key is worthless.
    await (await reg.pushManager.getSubscription())?.unsubscribe();
    const s = (await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: bytes(S.set.key) })).toJSON();
    await said('subscribe', { endpoint: s.endpoint, p256dh: s.keys.p256dh, auth: s.keys.auth }, 'Dieses Gerät bekommt jetzt Meldungen');
  } catch (e) { toast(`Das Anmelden hat nicht geklappt: ${e.message}`, true); }
}
/* A warning that is over does not have to stay on the phone's own screen. */
async function tidy() {
  const left = k => k === 'pair' ? S.pair?.length : S.alerts?.some(a => a.k === k);
  for (const n of await (await worker)?.getNotifications?.() || []) if (['pair', 'ram', 'disk', 'end', 'off', 'sleep'].includes(n.tag) && !left(n.tag)) n.close();
}
navigator.serviceWorker?.addEventListener('message', e => { if (e.data?.open) arrive(e.data.open); });
let lock = null;
async function awake() { try { if (keep.awake && !document.hidden) lock = await navigator.wakeLock?.request('screen'); else { await lock?.release(); lock = null; } } catch { /* the battery says no */ } }
addEventListener('beforeinstallprompt', e => { e.preventDefault(); U.install = e; paint(); });
addEventListener('appinstalled', () => { U.install = null; paint(); });
/* Where a notification or a shortcut leads. Some of it has to wait until the service has said what there is. */
function arrive(p, d) {
  if (p === 'go' || p === 'plays') U.later = { p, d, until: Date.now() + 20000 }; if (p === 'plays') U.view = 'fps';
  const t = { pair: 'geraete', geraete: 'geraete', seats: 'seats', plays: 'seats', system: 'system', start: 'start' }[p]; if (t && t !== U.tab) tab(t); else paint();
}

// ------------------------------------------------------------------ painting
const TABS = [['start', 'chip', 'Board'], ['seats', 'seat', 'Seats'], ['geraete', 'pad', 'Geräte'], ['system', 'sys', 'System']];
let due = 0;
function paint() { due ||= requestAnimationFrame(() => { due = 0; draw(); }); }
function draw() {
  const at = page();
  feed(); readout(); head(); notes(); mid(); modes();
  if (at === 'seats') seatsPage(); else if (at === 'geraete') geraete(); else if (at === 'system') system();
  part('tabs', TABS.map(([k, i, n]) => h`<button data-act="tab" data-v="${k}" aria-current="${at === k ? 'page' : 'false'}">${ic(i)}<span>${n}</span>${k === 'geraete' && S.pair?.length > 0 && h`<u></u>`}</button>`));
  part('strip', busy() ? h`<button data-act="tab" data-v="start"><b>${S.job.hint || S.job.steps.find(s => s.s === 'now')?.t || S.job.title}</b>${safeBars(S.job)}</button>` : '');
  drawSheet(); if (cockpit.open) cockpitView(); $$('.send, .to .seg, .views').forEach(fit); Live.want(); Remote.want(); Track.run(); measured(); follow();
}
/* A name says more than the picture beside it: where one would be cut, the pictures go. */
function fit(row) { row.classList.remove('tight', 'narrow'); for (const n of ['tight', 'narrow']) if ($$('span, small', row).some(e => e.scrollWidth > e.clientWidth)) row.classList.add(n); }
const safeBars = j => new Html(jobView(j).t.match(/<div class="bars">.*?<\/div>/s)?.[0] || '');
wide.addEventListener('change', paint);
// remote.js is loaded after this file and starts everything.
