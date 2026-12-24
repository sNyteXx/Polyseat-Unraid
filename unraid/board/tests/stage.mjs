// Plays the board's service for the app, without a host: every state can be put on the stage, and every action is
// written down and answered the way the real service answers it. The numbers are invented.
//
//   node stage.mjs [port] [scene]      open the address it prints in a browser
//   scenes: idle free vm running both job hand failed pair alerts recover empty busy many fresh unmeasured measuring
import { createServer } from 'node:http';
import { createHash } from 'node:crypto';
import { readFileSync, existsSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { png } from './png.mjs';

const WEB = join(dirname(fileURLToPath(import.meta.url)), '../web');
// The same list the service has, read from its source, so that a file it would not serve is missing here, too.
const RS = readFileSync(join(WEB, '../crates/board/src/web.rs'), 'utf8');
const FILES = new Map([...RS.matchAll(/^\s*"(\/[^"]*)" "([^"]+)" "([^"]+)"/gm)].map(m => [m[1], [m[2], m[3]]]));
const CSP = readFileSync(join(WEB, '../crates/board/src/http.rs'), 'utf8').match(/const POLICY: &str = "([^"]+)"/)[1].replace(/\\\n\s*/g, '');

const now = () => Math.floor(Date.now() / 1000);
/* What lets a device in here, the device the app runs on, and where a new one is sent. */
export const CODE = 'K7QF3MXN', KEY = 'the-key-of-the-stage', ME = 'c0ffee000001';
const HOME = 'https://192-168-1-10.0123456789abcdef0123456789abcdef01234567.myunraid.net:8443';
/* Looks like a QR code and says nothing: three corners and noise. */
const QR = (() => { const n = 41, noise = createHash('sha512').update('stage').digest(), corner = (x, y) => { for (const [a, b] of [[x, y], [n - 1 - x, y], [x, n - 1 - y]]) if (a < 8 && b < 8) return a < 7 && b < 7 && (a % 6 === 0 || b % 6 === 0 || a > 1 && a < 5 && b > 1 && b < 5); }; let path = ''; for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (corner(x, y) ?? (noise[(x * 7 + y * 13) % 64] >> (x * y + x) % 8 & 1)) path += `M${x} ${y}h1v1h-1z`; return { size: n, path }; })();
const GAMES = {
  seat1: ['Desktop', 'Steam Big Picture', 'Astro Bot', 'GTA VI', 'Phantom Blade Zero', 'Phantom Blade Zero (Steam Input)', 'Zelda: Ocarina of Time', 'Crimson Desert Mod Manager', 'Lutris', 'Heroic', '<b>Böse</b> & "Söhne"'],
  seat2: ['Desktop', 'Steam Big Picture', 'Once Human', 'Crimson Desert', 'Faugus', 'Lutris'],
};
const PLAIN = ['Crimson Desert Mod Manager', 'Faugus'];
const id = n => createHash('sha256').update(n).digest().readUInt32BE() >>> 1;
/* Plugged into the server, each once. The service has them from the owner's list, whether Polyseat runs or not. */
const PADS = [{ n: 'Razer Huntsman Elite', kind: 'keyboard' }, { n: 'Razer Naga Pro', kind: 'mouse' }, { n: 'Steam Controller Puck', kind: 'controller' }];
const seat = (n, more = {}) => ({ n: `seat${n}`, label: `Seat ${n}`, state: 'off', ready: false, busy: '', pct: null, error: '', auto: n === 1, updates: n === 2 ? 3 : 0, app: null, streams: [], out: null, mem: null, cores: null, windows: [], game: null, off: null, pads: n === 1 ? PADS : [], ...more });
const live1 = () => seat(1, {
  state: 'running', ready: true, mem: 14.2, cores: 6.1, app: { n: 'GTA VI', id: id('GTA VI'), dev: 'shield', since: now() - 6000, w: 3840, h: 2160, fps: 60, hdr: true }, streams: ['shield'], out: { w: 3840, h: 2160, hz: 120 },
  game: { n: 'GTA VI', g: id('GTA VI'), since: now() - 5900 },
  windows: [{ id: 21, t: 'Steam', a: 'steam', f: false, v: false, g: id('Steam Big Picture') }, { id: 34, t: 'GTA VI', a: 'gamescope', f: true, v: true, g: id('GTA VI') }, { id: 27, t: 'GTA 6 Karte\u2028<script>alert(1)</script> — Mozilla Firefox', a: 'firefox', f: false, v: false, g: null }, { id: 40, t: 'Lutris', a: 'net.lutris.Lutris', f: false, v: false, g: id('Lutris') }],
});
const JOB = (at, more = {}) => {
  const steps = [['Pakete prüfen', 6], ['GPU übernehmen', 34], ['Container-Dienst starten', 38], ['Polyseat starten', 3], ['Seat 1 hochfahren', 14], ['Moonlight am Shield öffnen', 5], ['Auf das Bild warten', 8]];
  return { id: 7, kind: 'go', title: 'GTA VI am Shield', steps: steps.map(([t, e], i) => ({ t, e, s: i < at ? 'done' : i === at ? 'now' : 'wait', at: i <= at ? now() - 12 : 0 })), hint: '', error: '', stays: false, grace: 0, done: false, since: now() - 30, dev: 'shield', seat: 'seat1', ...more };
};
/* A job in its first seconds, and after them. */
const soon = (job, grace, begun = false) => ({ ...job, grace: begun ? 0 : grace, steps: [{ t: 'Geht gleich los', e: grace, s: begun ? 'done' : 'now', at: now() }, ...job.steps.map((x, i) => ({ ...x, s: begun && !i ? 'now' : 'wait', at: 0 }))] });
/* The pictures of one second of a game, in tenths of a millisecond: even at its limit, but some come late. Always the same ones. */
const pictures = (cap, n) => {
  const t = [], x = []; let left = 10000, i = 0; const noise = k => Math.sin(n * 91.7 + k * 12.9898) * 43758.5453 % 1;
  while (left > 0) { const late = n % 4 === 1 && i === 31, ms = Math.round(late ? 380 + 160 * Math.abs(noise(7)) : 10000 / cap * (1 + 0.16 * noise(i) + 0.05 * Math.sin((n * cap + i) / 40))); if (late) x.push(t.length); t.push(ms); left -= ms; i++; }
  return { t, x };
};
const still = (why, more = {}) => ({ why, n: '', g: null, since: 0, fps: 0, avg: 0, low: 0, hits: 0, worst: 0, cap: 0, rate: 0, steps: [], fit: null, k: 0, t: [], x: [], by: null, test: null, ...more });
const played = s => still('', { n: s.game.n, g: s.game.g, since: s.game.since + 40, fps: 97.4, avg: 96.8, low: 61.3, hits: 12, worst: 84, cap: 120, rate: 120, steps: steps(120), fit: 60, k: 1, ...pictures(100, 1), by: ['»fotos«', 3.4, true] });
/* Half as many pictures as the device gets, a third, and so on. */
const steps = rate => [2, 3, 4, 5, 6, 7, 8].filter(n => rate % n === 0 && rate / n >= 30).map(n => rate / n);
/* Reports, the newest first: the same game three ways, and two evenings. */
const play = (end, min, n, avg, low, hits, more = {}) => ({
  id: end - Math.round(min * 60) - 3, end, seat: 'seat1', n, g: id('GTA VI'), p: 'gta6', dev: ['Tablet'], w: 2960, h: 1848, cap: 120, rate: 120, mixed: false, fit: null, test: false, s: Math.round(min * 60), avg, low, low1: +(low * 0.7).toFixed(1), hits, worst: hits ? 40 + hits * 3 : 19,
  temp: [63.8, 71], watt: [221.4, 249], load: [93.1, 99], vram: [12.4, 13.1], cores: [6.2, 9.8], why: null, ...more,
});
const PLAYS = () => [
  play(now() - 700, 1, 'GTA VI (Vulkan)', 104.2, 78.4, 1, { test: true }), play(now() - 1300, 1, 'GTA VI (DX11)', 88.7, 52.9, 9, { test: true, watt: [239.5, 250], why: { k: 'own', n: '', hits: 7, s: 12, cores: 17.4 } }), play(now() - 1900, 1, 'GTA VI', 96.1, 60.8, 3, { test: true, why: { k: '', n: '', hits: 0, s: 0, cores: 0 } }),
  play(now() - 9400, 97, 'GTA VI', 94.6, 58.2, 31, { dev: ['Tablet', 'Shield'], mixed: true, fit: 60, why: { k: 'who', n: '»modell-server«', hits: 24, s: 340, cores: 6.2 } }), play(now() - 93000, 42, 'Astro Bot', 59.9, 57.1, 0, { g: id('Astro Bot'), p: 'astro', dev: ['Shield'], w: 3840, h: 2160, cap: 60, rate: 60, temp: null, watt: null, load: null, vram: null }),
];
/* The line of a report: how it went, and its slowest moments. */
const curve = r => { const n = Math.min(200, Math.max(10, r.s)), at = i => r.avg * (1 + 0.07 * Math.sin(i / 9) + 0.03 * Math.sin(i * 1.7)); return { s: r.s / n, avg: Array.from({ length: n }, (_, i) => Math.round(Math.min(r.cap, at(i)))), low: Array.from({ length: n }, (_, i) => Math.round(i % 23 === 11 && r.hits ? 22 : Math.min(r.low * 1.1, at(i)) * (0.93 + 0.05 * Math.sin(i)))) }; };
/* Of some hitches there is a picture. Each of them has a colour of its own. */
const pose = (r, i) => png(128, 72, [255 - i * 30, 110 + i * 14, 60 + i * 24]).toString('base64');
const hitches = (r, look) => Array.from({ length: r.hits > 2 ? Math.min(7, r.hits) : 0 }, (_, i) => ({ at: Math.round(r.s * (0.06 + 0.13 * i)), ms: 62 + i * 37 % 90, by: i % 3 && r.why?.n || null, jpeg: look(r, i) }));

export function scene(name) {
  const play = { state: 'idle', gpu: '', since: null, until: null, sleep: null, extend: true, reason: '', last: { at: now() - 9000, clean: true, reason: 'stop-requested', t: 'Von Hand beendet.' } };
  const s = {
    host: { name: 'Tower', cpu: 'i7-14700K', gpu: 'RTX 5070 Ti', unraid: '7.4.1', version: '0.1.0', vm: true },
    cpu: { load: 9, temp: 52, watt: 69, mhz: 5500, p: 16, t: [10, 1, 2, 3, 4, 3, 3, 2, 2, 96, 14, 34, 5, 2, 1, 2, 3, 7, 4, 4, 5, 3, 4, 6, 4, 6, 3, 2] },
    gpu: { ok: true, temp: 58, load: 97, watt: 236, limit: 250, vram: 12.5, total: 16, mhz: 2647, owner: 'ki', who: 'modell-server', moving: false },
    mem: { total: 78.3, free: 30.9, floor: [4, 2], warn: 7, parts: [{ k: 'work', n: 'Dev-Container', v: 10.2 }, { k: 'docker', n: 'Docker', v: 21.1 }, { k: 'arc', n: 'ZFS-Cache', v: 3.7 }, { k: 'rest', n: 'System', v: 12.4 }] },
    top: [['Dev-Container', 10.2], ['android-host', 5], ['modell-server', 4], ['ZFS-Cache', 3.7], ['paperless', 1.3], ['fotos', 1.1]].map(([n, v]) => ({ n, v })),
    pools: [{ n: 'Seats', used: 231, size: 280, temp: null }, { n: 'cache', used: 897, size: 1044, temp: 47 }, { n: 'download', used: 2959, size: 4722, temp: 45 }, { n: 'Array', used: 44500, size: 46561, temp: 26 }],
    hist: { at: now() - 20, gt: [], gl: [], ct: [], cl: [], rf: [] }, play, seats: [seat(1), seat(2)], pair: [], job: null, alerts: [], calm: { first: false, held: [] },
    games: Object.fromEntries(Object.entries(GAMES).map(([k, list]) => [k, { games: list.map(n => ({ id: id(n), n, art: n.startsWith('<') ? '' : 'v1' })), clients: k === 'seat1' ? [{ n: 'SHIELDAndroidTV', id: 'c1', on: true }, { n: 'Surface', id: 'c2', on: true }, { n: 'TabS9-Ultra', id: 'c3', on: true }] : [{ n: 'SHIELDAndroidTV', id: 'c4', on: true }] }])),
    devices: [
      { id: 'shield', n: 'Shield', kind: 'tv', by: 'adb', ready: true, proven: true, clients: ['SHIELDAndroidTV'], seats: ['seat1', 'seat2'], mode: '3840x2160@120Hz', addr: '192.168.0.20:5555', service: '', helper: null },
      { id: 'surface', n: 'Surface', kind: 'laptop', by: 'helper', ready: false, proven: false, clients: ['Surface'], seats: ['seat1'], mode: '', addr: '', service: '', helper: { n: '', todo: [] } },
      { id: 'tablet', n: 'Tablet', kind: 'tablet', by: 'hand', ready: false, proven: false, clients: ['TabS9-Ultra'], seats: ['seat1'], mode: '2960x1848@240Hz', addr: '', service: '', helper: null },
    ],
    plays: PLAYS(), last: { dev: 'tablet', seat: 'seat1', app: id('GTA VI'), n: 'GTA VI', at: now() - 15300 },
    set: { fps: true, shots: true, first: true, quiet: [], limits: [], notify: { pair: true, ram: true, end: true, ready: true, broken: true, report: true, ram_gb: 7 }, key: 'BNcRdreALRFXTkOOUHK1EtK2wtaz5Ry4YfYCA_0QTpQtUbVlUls0VJXg7A8u-Ts1XbjhazAkj7I99e8QcYP7DkM', home: { url: '', set: false }, keys: [{ id: ME, name: 'Mein Handy', added: now() - 9e6, seen: now() - 30, helper: false, notify: false }, { id: 'c0ffee000002', name: 'Tablet', added: now() - 8e6, seen: now() - 3e5, helper: false, notify: true }, { id: 'c0ffee000003', name: 'Helfer am Surface', added: now() - 7e6, seen: now() - 40, helper: true, notify: false }] },
  };
  for (let i = 0; i < 60; i++) { const play = i > 22 && i < 47; s.hist.gt.push(i === 13 ? null : Math.round(play ? 66 - 22 * Math.exp(-(i - 22) / 4) + Math.sin(i) : 44 + 4 * Math.sin(i / 5))); s.hist.gl.push(i === 13 ? null : Math.round(play ? 93 + 5 * Math.sin(i * 2) : i % 11 > 7 ? 60 : 4)); s.hist.ct.push(Math.round(play ? 71 + 3 * Math.sin(i * 1.7) : 50 + 3 * Math.sin(i))); s.hist.cl.push(Math.round(play ? 42 + 9 * Math.sin(i * 1.3) : 9 + 4 * Math.sin(i * 2))); s.hist.rf.push(+(play ? 14 - 5 * Math.sin((i - 22) / 9) : 31 + Math.sin(i / 7)).toFixed(1)); }
  const running = () => {
    Object.assign(play, { state: 'running', gpu: 'nvidia', since: now() - 6135, until: now() + 15400 }); s.seats = [live1(), seat(2, { state: 'stopped' })];
    Object.assign(s.gpu, { owner: 'polyseat', who: '', temp: 64, load: 93, watt: 221, vram: 12.6 }); Object.assign(s.cpu, { load: 38, temp: 71, watt: 118, t: [70, 44, 88, 52, 63, 30, 91, 47, 58, 72, 66, 31, 80, 49, 73, 28, 22, 17, 34, 12, 9, 14, 26, 31, 8, 11, 19, 24] });
    s.calm.first = true; s.mem = { ...s.mem, free: 16.4, parts: [{ k: 'seat1', n: 'Seat 1', v: 14.2 }, ...s.mem.parts] };
  };
  ({
    idle() {}, free() { Object.assign(s.gpu, { owner: 'frei', who: '', temp: 31, load: 0, watt: 12, vram: 0.4 }); },
    vm() { Object.assign(s.gpu, { owner: 'vm', who: 'GamingVM', ok: false }); }, running,
    both() { running(); Object.assign(s.seats[0], { streams: [], off: now() + 1500 }); s.seats[1] = seat(2, { state: 'running', ready: true, mem: 9.8, streams: ['tablet'], app: { n: 'Once Human', id: id('Once Human'), dev: 'tablet', since: now() - 900, w: 2960, h: 1848, fps: 120, hdr: false }, game: { n: 'Once Human', g: id('Once Human'), since: now() - 880 }, windows: [{ id: 5, t: 'Once Human', a: 'steam_app_2139460', f: true, v: true, g: id('Once Human') }] }); play.sleep = now() + 1700; s.calm.held = ['»medien«']; Object.assign(s.set, { quiet: [{ n: '»medien«', cores: 1 }, { n: 'der Dev-Container', cores: 4 }], limits: [{ n: 'GTA VI', fps: 60 }] }); },
    job() { s.job = JOB(1); play.state = 'starting'; s.gpu.moving = true; }, hand() { running(); s.seats[0].streams = []; s.job = JOB(6, { title: 'GTA VI am Tablet', dev: 'tablet', hint: 'Öffne Moonlight am Tablet und wähle Seat 1, „GTA VI“' }); },
    failed() { s.job = JOB(5, { error: 'Shield: Das Gerät antwortet nicht. Ist es eingeschaltet?' }); s.job.steps[5].s = 'fail'; }, pair() { running(); s.pair = [{ seat: 'seat1', id: 'p1', name: 'Ein neues Gerät', since: now() - 20 }]; },
    alerts() { running(); play.until = now() + 800; play.sleep = now() + 250; s.alerts = [{ k: 'sleep', lv: 2, t: 'Polyseat geht in 4 Minuten schlafen', b: '' }, { k: 'ram', lv: 3, t: 'Nur noch 4,8 GB RAM frei', b: 'Unter 4 GB beendet Polyseat die Session. Am meisten belegen: Seat 1 31,0 GB, Dev-Container 10,2 GB.' }]; s.mem.free = 4.8; },
    recover() { Object.assign(play, { state: 'recover', reason: 'Sie kam nicht zu Ende, zum Beispiel weil der Server neu startete.' }); s.alerts = [{ k: 'recover', lv: 3, t: 'Die letzte Session endete unsauber', b: '' }]; },
    empty() { s.devices = []; s.seats = [seat(1)]; for (const g of Object.values(s.games)) g.clients = []; s.host.vm = false; }, busy() { play.state = 'busy'; },
    // More devices than there is room for, one of them paired without a name, and a container with a long one.
    many() { s.devices.push({ id: 'unbenannt', n: 'Unbenannt', kind: 'pc', by: 'hand', ready: false, proven: false, clients: ['roth'], seats: ['seat2'], mode: '', addr: '', service: '', helper: null }); s.games.seat2.clients.push({ n: 'roth', id: 'c9', on: true }); s.top[1].n = 'modell-server-gross-q25'; },
    // A visitor who has never played, and somebody who does not want to be measured.
    fresh() { s.plays = []; s.last = null; }, unmeasured() { running(); s.set.fps = false; }, measuring() { running(); },
  })[name]?.();
  s.fps = Object.fromEntries(s.seats.map(x => [x.n, !s.set.fps ? still('off') : x.streams.length && x.game ? played(x) : still('idle')])); if (name === 'measuring') s.fps.seat1.test = { wait: 0, left: 31 };
  return s;
}

/* The little of a WebSocket that a test needs. */
function socket(req, sock, onText) {
  const key = createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  sock.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${key}\r\nSec-WebSocket-Protocol: board\r\n\r\n`);
  const send = t => { const b = Buffer.from(t); sock.write(Buffer.concat([Buffer.from(b.length < 126 ? [0x81, b.length] : [0x81, 126, b.length >> 8, b.length & 255]), b])); };
  let buf = Buffer.alloc(0);
  sock.on('data', d => {
    buf = Buffer.concat([buf, d]);
    for (;;) {
      if (buf.length < 6) return; let n = buf[1] & 127, at = 2; if (n === 126) { n = buf.readUInt16BE(2); at = 4; } if (buf.length < at + 4 + n) return;
      const mask = buf.subarray(at, at + 4), body = Buffer.from(buf.subarray(at + 4, at + 4 + n)).map((x, i) => x ^ mask[i % 4]), op = buf[0] & 15; buf = buf.subarray(at + 4 + n);
      if (op === 8) return sock.end(); if (op === 1) onText(body.toString(), send);
    }
  });
  sock.on('error', () => {}); return send;
}

const tile = (n, w, h_) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h_}" width="${w}" height="${h_}"><defs><linearGradient id="g" x2="0" y2="1"><stop stop-color="hsl(${id(n) % 360} 55% 42%)"/><stop offset="1" stop-color="hsl(${(id(n) + 60) % 360} 60% 14%)"/></linearGradient></defs><rect width="100%" height="100%" fill="url(#g)"/><circle cx="${w / 2}" cy="${h_ * 0.3}" r="${w * 0.24}" fill="hsl(${(id(n) + 180) % 360} 70% 70% / .8)"/><text x="50%" y="66%" fill="#fff" font-family="sans-serif" font-weight="700" font-size="${w / 11}" text-anchor="middle">${n.replace(/[<&>]/g, '').slice(0, 18)}</text></svg>`;

/* opt.art(seat, name) may bring other covers, false for one with nothing on it, and opt.pose(report, i) other pictures of
   hitches. Returns {port, url, state, calls, keys, joined, set(patch), close()}.
   calls: what was asked for, keys: what the touchpad sent, joined: the names of the devices that used the code. */
export function stage({ port = 0, name = 'idle', art = null, pose: look = pose, live = true } = {}) {
  const st = { state: scene(name), calls: [], keys: [], joined: [], answers: {}, version: '0.1.0', good: [KEY] }, open = new Set();
  const say = patch => { for (const r of open) r.write(`data: ${JSON.stringify(patch)}\n\n`); };
  st.set = patch => { Object.assign(st.state, patch); say(patch); };
  /* One more second of what is played, and of what is measured. */
  st.tick = () => {
    const { fps } = st.state; let all = {};
    for (const [n, f] of Object.entries(fps)) if (!f.why) {
      const p = pictures(100, f.k + 1), sum = p.t.reduce((a, b) => a + b); Object.assign(f, p, { k: f.k + 1, fps: +(p.t.length / sum * 1e4).toFixed(1), hits: f.hits + p.x.length });
      if (f.test?.wait) f.test.wait--; else if (f.test) { f.test.left--; if (f.test.left <= 0) { const asked = f.test.asked || 60; f.test = null; all = { plays: st.state.plays = [play(now(), asked / 60, f.n, 97.3, 62.4, 2, { id: now(), test: true, seat: n, g: f.g }), ...st.state.plays] }; } }
    }
    st.set({ fps, ...all });
  };
  const server = createServer((q, r) => {
    const u = new URL(q.url, 'http://x'), json = (code, v) => { r.writeHead(code, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' }); r.end(JSON.stringify(v)); };
    const f = FILES.get(u.pathname);
    if (f) { r.writeHead(200, { 'Content-Type': f[1], 'Cache-Control': 'no-cache', 'X-Content-Type-Options': 'nosniff', ...(CSP && { 'Content-Security-Policy': CSP }) }); const b = readFileSync(join(WEB, f[0])); return r.end(u.pathname === '/' ? String(b).replace('@VERSION@', st.version) : b); }
    if (st.closed) return json(st.code || 502, { error: st.closed });
    if (u.pathname === '/api/join' && q.method === 'POST') {
      let b = ''; q.on('data', d => { b += d; }); q.on('end', () => {
        const d = JSON.parse(b); if (d.code.replace(/[^a-z0-9]/gi, '').toUpperCase() !== CODE) return json(403, { error: 'Dieser Code stimmt nicht oder ist abgelaufen' });
        st.joined.push(d.name); st.good = [KEY]; json(200, { id: ME, key: KEY });
      }); return;
    }
    if (u.pathname.startsWith('/api/') && u.pathname !== '/api/art' && !st.good.includes(q.headers.authorization?.replace(/^Bearer /, ''))) return json(401, { error: 'Dieses Gerät ist noch nicht verbunden' });
    if (u.pathname === '/api/state') return json(200, st.state);
    if (u.pathname === '/api/events') {
      r.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-store' }); r.write(`retry: 1500\nevent: hello\ndata: ${JSON.stringify({ now: now(), version: st.hello || st.version, me: ME })}\n\ndata: ${JSON.stringify(st.state)}\n\n`);
      open.add(r); q.on('close', () => open.delete(r)); return;
    }
    if (u.pathname === '/api/art') {
      const g = st.state.games[u.searchParams.get('seat')]?.games.find(x => String(x.id) === u.searchParams.get('id')), own = g && art?.(u.searchParams.get('seat'), g.n);
      if (!g || g.art !== u.searchParams.get('v') || own === false || !own && PLAIN.includes(g.n)) return json(404, { error: 'Kein Bild' });
      r.writeHead(200, { 'Content-Type': own ? 'image/png' : 'image/svg+xml' }); return r.end(own || tile(g.n, 240, 360));
    }
    if (u.pathname === '/api/play') { const p = st.state.plays.find(x => String(x.id) === u.searchParams.get('id')); return p ? json(200, { ...p, line: curve(p), shots: hitches(p, look), steps: steps(p.rate), can: /^»|^der Dev/.test(p.why?.n || '') }) : json(404, { error: 'Diese Auswertung gibt es nicht mehr' }); }
    if (u.pathname === '/api/shot') {
      const s = st.state.seats.find(x => x.n === u.searchParams.get('seat')), w = s?.windows.find(x => x.f); st.shots = (st.shots || 0) + 1; if (s?.state !== 'running') return json(503, { error: 'Der Seat läuft nicht' });
      r.writeHead(200, { 'Content-Type': 'image/svg+xml', 'Cache-Control': 'no-store' }); return r.end(tile(w?.t || 'Desktop', 960, 540));
    }
    if (u.pathname === '/api/do' && q.method === 'POST') {
      let b = ''; q.on('data', d => { b += d; }); q.on('end', () => {
        const d = JSON.parse(b), set = keys => st.set({ set: { ...st.state.set, keys } }), { keys } = st.state.set; st.calls.push(d);
        const own = st.answers[d.do]; if (own) { const a = typeof own === 'function' ? own(d, st) : own; return json(a.code || 200, a.body ?? a); }
        if (d.do === 'focus') { const s = st.state.seats.find(x => x.n === d.seat); s.windows.forEach(w => { w.f = w.v = w.id === d.id; }); st.set({ seats: st.state.seats }); }
        if (d.do === 'pair') st.set({ pair: [] });
        if (d.do === 'dismiss') st.set({ job: null });
        if (d.do === 'subscribe' || d.do === 'unsubscribe') set(keys.map(k => k.id === ME ? { ...k, notify: d.do === 'subscribe' } : k));
        if (d.do === 'key_save') set(keys.map(k => k.id === d.id ? { ...k, name: d.name } : k));
        if (d.do === 'key_remove') { if (d.id === ME) { st.good = []; st.cut(); } else set(keys.filter(k => k.id !== d.id)); }
        const at = { invite: '', helper_page: '/tablet' }[d.do]; if (at !== undefined) return json(200, { code: `${CODE.slice(0, 4)}-${CODE.slice(4)}`, until: now() + 600, url: `${HOME}${at || '/'}#${CODE}`, short: `192.168.1.10:8443${at}`, qr: QR });
        if (d.do === 'helper_line') return json(200, { line: `irm '${HOME}/helper/windows.ps1?code=${CODE}' | iex`, until: now() + 600 });
        if (d.do === 'play_extend') { st.state.play.until += d.minutes * 60; st.set({ play: st.state.play }); return json(200, { until: st.state.play.until }); }
        if (d.do === 'sleep') { st.state.play.sleep = d.minutes ? now() + d.minutes * 60 : null; st.set({ play: st.state.play }); return json(200, { sleep: st.state.play.sleep }); }
        if (d.do === 'measure') { st.state.fps[d.seat].test = d.seconds ? { wait: 5, left: d.seconds } : null; st.set({ fps: st.state.fps }); }
        if (d.do === 'play_forget') st.set({ plays: st.state.plays.filter(p => p.id !== d.id) });
        for (const k of ['fps', 'shots', 'first']) if (d.do === 'settings' && d[k] !== undefined) st.set({ set: { ...st.state.set, [k]: d[k] } });
        /* What is on a list is put there anew or taken off. */
        const list = (k, n, x) => st.set({ set: { ...st.state.set, [k]: [...st.state.set[k].filter(y => y.n !== n), ...x ? [{ n, ...x }] : []] } });
        if (d.do === 'limit') list('limits', d.game, d.fps && { fps: d.fps });
        if (d.do === 'quiet') { list('quiet', d.who, d.on && { cores: d.who === 'der Dev-Container' ? 4 : 1 }); if (st.state.calm.first) st.set({ calm: { ...st.state.calm, held: st.state.set.quiet.map(q => q.n) } }); }
        if (['go', 'resume'].includes(d.do) && d.grace) { const job = JOB(0, d.do === 'go' ? {} : { dev: d.device || st.state.last.dev }); st.set({ job: soon(job, d.grace) }); setTimeout(() => { if (st.state.job?.grace && !st.state.job.error) st.set({ job: soon(job, d.grace, true) }); }, d.grace * 1000).unref(); return json(200, { job: 7 }); }
        if (d.do === 'resume') { st.set({ job: JOB(0, { dev: d.device || st.state.last.dev }) }); return json(200, { job: 7 }); }
        if (['go', 'mode', 'play_start', 'play_stop', 'seat_restart', 'play_recover'].includes(d.do)) { st.set({ job: JOB(0, d.do === 'go' ? {} : { kind: 'start', title: 'Polyseat starten', dev: '' }) }); return json(200, { job: 7 }); }
        json(200, { ok: true });
      }); return;
    }
    json(404, { error: 'Hier ist nichts' });
  });
  server.on('upgrade', (q, s) => { if (q.headers['sec-websocket-protocol'] !== `board, ${st.good[0]}`) return s.end('HTTP/1.1 401 Unauthorized\r\n\r\n'); const send = socket(q, s, t => { const m = JSON.parse(t); if (m[0] !== 'p') st.keys.push(m); if (m[0] === 't' && m[1].includes('€')) send('{"cannot":"€"}'); }); setTimeout(() => send(st.remote || '{"ok":true}'), 30); });
  const beat = live && setInterval(() => { const c = st.state.cpu; c.t = c.t.map(x => Math.max(0, Math.min(100, Math.round(x + (Math.random() - 0.5) * 14)))); c.load = Math.round(c.t.reduce((a, b) => a + b) / c.t.length); say({ cpu: c }); st.tick(); }, 1000);
  const quiet = !live && setInterval(() => { for (const r of open) r.write('event: beat\ndata: 1\n\n'); }, 4000);
  return new Promise(done => server.listen(port, '127.0.0.1', () => { st.port = server.address().port; st.url = `http://127.0.0.1:${st.port}/`; st.close = () => { clearInterval(beat); clearInterval(quiet); for (const r of open) r.destroy(); server.closeAllConnections(); server.close(); }; st.cut = () => { for (const r of open) r.destroy(); }; done(st); }));
}

if (process.argv[1] && existsSync(process.argv[1]) && fileURLToPath(import.meta.url) === process.argv[1]) {
  const [, , port = '8790', name = 'idle'] = process.argv, s = await stage({ port: +port, name });
  console.log(`${s.url}#${CODE}  (${name})`);
}
