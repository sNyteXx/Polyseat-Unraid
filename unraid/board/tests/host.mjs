// An Unraid server that is a directory: everything the board's service reads, the controller, polyseatd, a seat's
// Sunshine, Docker and Home Assistant, all as small as the service needs them and quick to change from a test. The board is
// reached as from a phone at home: through its LAN address, with TLS and with a key.
import { createServer } from 'node:http';
import { createServer as listen } from 'node:net';
import { createServer as createTls } from 'node:https';
import { createHmac, createHash, randomBytes } from 'node:crypto';
import { execFile, execFileSync, spawn } from 'node:child_process';
import { appendFileSync, chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { picture, png } from './png.mjs';

export const wait = ms => new Promise(r => setTimeout(r, ms));
/* From service.sh: the certificates of this run, and the part of Unraid's host names that no two servers share. */
const { CERTS, HASH } = process.env;
export const PORT = 8443;
const now = () => Math.floor(Date.now() / 1000);

/* The seat's own address: the board connects to it as to a container, so it cannot be one of this machine alone. */

let pems;
const certificate = () => pems ||= (() => {
  const d = mkdtempSync(join(tmpdir(), 'board-cert-'));
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:prime256v1', '-nodes', '-days', '2', '-subj', '/CN=polyseat', '-addext', 'subjectAltName=DNS:polyseat', '-keyout', `${d}/key`, '-out', `${d}/cert`], { stdio: 'ignore' });
  const p = { key: readFileSync(`${d}/key`), cert: readFileSync(`${d}/cert`) }; rmSync(d, { recursive: true }); return p;
})();

/* One point and one and a third colours, which is more than the library can take. */
export const TRAP = picture(1, 1, Buffer.alloc(2), [1, 2, 3, 4]);

/* An Android television that lets everybody in over ADB and has more than one Moonlight. hosts: by package, the ids of the
   seats each of them is paired with. told: what was done to it, without the looks at it. front: what is on its screen. */
export async function television(address, hosts) {
  const TRAMPOLINE = 'com.limelight.ShortcutTrampoline', tv = { told: [], front: '', at: `${address}:5555` }, answer = c => {
    const model = 'SHIELD Android TV', of = /^dumpsys package (\S+) /.exec(c)?.[1], node = (p, kind, text) => `<node index="0" text="${text}" class="android.widget.${kind}" package="${p}" />`;
    if (c.startsWith('getprop ')) return c.endsWith('model') ? model : '11';
    if (of) return hosts[of] ? '    versionName=12.2' : '';
    if (c.startsWith('dumpsys shortcut ')) return Object.entries(hosts).flatMap(([p, ids]) => ids.map(id => `            intents=[Intent { act=android.intent.action.VIEW cmp=${p}/${TRAMPOLINE} }/PersistableBundle[{Name=x, UUID=${id}}]]`)).join('\n');
    if (c.startsWith('dumpsys power ')) return '  mWakefulness=Awake';
    if (c.startsWith('dumpsys activity ')) return `      * Hist #0: ActivityRecord{e41b0c9 u0 ${tv.front || 'com.google.android.tvlauncher/.MainActivity'} t45}`;
    if (c.startsWith('uiautomator ')) { const p = tv.front.split('/')[0]; return tv.front.endsWith(TRAMPOLINE) ? [['TextView', 'Verbindungsfehler'], ['TextView', 'Host nicht gefunden'], ['Button', 'OK']].map(x => node(p, ...x)).join('') : ''; }
    tv.told.push(c); const [, p, id] = / -n (\S+?)\/\S+ --es UUID (\S+)/.exec(c) || []; tv.front = p ? `${p}/${hosts[p]?.includes(id) ? 'com.limelight.Game' : TRAMPOLINE}` : ''; return 'Starting: Intent { }';
  };
  const server = listen(s => {
    let b = Buffer.alloc(0), n = 0; s.on('error', () => {});
    const say = (name, a0, a1, text = '') => { const d = Buffer.from(text), head = Buffer.alloc(24); head.write(name, 'latin1'); [a0, a1, d.length, d.reduce((a, x) => a + x, 0), ~head.readInt32LE() >>> 0].forEach((x, i) => head.writeUInt32LE(x >>> 0, 4 + 4 * i)); s.write(Buffer.concat([head, d])); };
    s.on('data', d => {
      for (b = Buffer.concat([b, d]); b.length >= 24 && b.length >= 24 + b.readUInt32LE(12);) {
        const end = 24 + b.readUInt32LE(12), name = b.toString('latin1', 0, 4), from = b.readUInt32LE(4), text = b.toString('utf8', 24, end - 1); b = b.subarray(end);
        if (name === 'CNXN') say('CNXN', 0x01000001, 4096, 'device::'); if (name === 'OPEN') { const out = answer(text.replace(/^shell:/, '')); say('OKAY', ++n, from); if (out) say('WRTE', n, from, out); say('CLSE', n, from); }
      }
    });
  });
  await new Promise(d => server.listen(5555, address, d)); tv.off = () => server.close(); return tv;
}

/* space: gigabytes of a file system of its own for the seats. It holds next to nothing, so it costs nothing.
   closed: the door is not expected to open by itself, so no device is connected either. */
export async function host({ binary, ip, config = {}, sleep = null, before = null, space = null, closed = false }) {
  const h = { root: mkdtempSync(join(tmpdir(), 'board-host-')), calls: [], smi: [], web: [], home: [], ip, closed: [], eyes: [] }, at = p => join(h.root, p);
  const put = (p, text, mode) => { const f = at(p); mkdirSync(dirname(f), { recursive: true }); writeFileSync(`${f}.new`, typeof text === 'object' && !Buffer.isBuffer(text) ? JSON.stringify(text) : text); if (mode) chmodSync(`${f}.new`, mode); renameSync(`${f}.new`, f); };
  const drop = p => rmSync(at(p), { force: true }); Object.assign(h, { at, put, drop });
  const RUN = 'var/run/polyseat-unraid', DATA = 'mnt/cache/polyseat', seatRoot = s => `${DATA}/incus/incus/storage-pools/default/containers/${s}/rootfs`;
  h.inside = (s, p) => `${seatRoot(s)}${p}`; h.room = (gb, how = 'remount,') => execFileSync('mount', ['--options-mode', 'ignore', '-t', 'tmpfs', '-o', `${how}size=${gb * 1024}m,mode=755`, 'none', at(DATA)]); if (space) { mkdirSync(at(DATA), { recursive: true }); h.room(space, ''); }

  // ---------------------------------------------------------------- the machine
  h.ticks = 0;
  h.cpu = () => { h.ticks += 100; const t = h.ticks, line = (n, busy) => `cpu${n} ${busy} 0 0 ${t - busy} 0 0 0 0 0 0`; put('proc/stat', ['cpu  1 0 0 1 0 0 0 0 0 0', ...Array.from({ length: 8 }, (_, i) => line(i, Math.round(t * (i + 1) / 10)))].join('\n') + '\nintr 0\n'); put('sys/class/powercap/intel-rapl:0/energy_uj', String(5e6 + t * 1e6)); };
  h.cpu(); put('sys/class/powercap/intel-rapl:0/max_energy_range_uj', '262143328850'); put('sys/devices/cpu_core/cpus', '0-3\n');
  for (const i of [0, 2]) put(`sys/devices/system/cpu/cpu${i}/cpufreq/scaling_cur_freq`, '5400000\n');
  /* A USB device. parts: class and protocol of its interfaces. give: the owner's list of what belongs to which seat. */
  h.plug = (at, id, product, parts) => { const d = `sys/bus/usb/devices/${at}`, [v, p] = id.split(':'); for (const [f, x] of Object.entries({ idVendor: v, idProduct: p, product, manufacturer: product.split(' ')[0] })) put(`${d}/${f}`, `${x}\n`); parts.forEach(([c, x], i) => { put(`${d}/${at}:1.${i}/bInterfaceClass`, `${c}\n`); put(`${d}/${at}:1.${i}/bInterfaceProtocol`, `${x}\n`); }); };
  h.give = list => put('boot/config/plugins/polyseat-unraid/assign.json', list.map(([id, seat]) => ({ vendor: id.split(':')[0], product: id.split(':')[1], seat })));
  h.plug('3-3', '1532:0226', 'Razer Huntsman Elite', [['03', '01'], ['03', '01'], ['03', '02']]); h.plug('3-1.3', '28de:1304', 'Steam Controller Puck', [['02', '00'], ['03', '00'], ['03', '00']]); h.plug('3-4', '1532:008f', 'Razer Naga Pro', [['03', '02']]); h.give([['1532:0226', 'seat1'], ['28de:1304', 'seat1'], ['1532:0090', 'seat1']]);
  put('sys/class/hwmon/hwmon3/name', 'coretemp\n'); put('sys/class/hwmon/hwmon3/temp1_label', 'Package id 0\n'); put('sys/class/hwmon/hwmon3/temp1_input', '52000\n'); put('proc/cpuinfo', 'processor : 0\nmodel name\t: Intel(R) Core(TM) i7-14700K\n');
  h.ram = free => put('proc/meminfo', `MemTotal:       82084412 kB\nMemFree: 1 kB\nMemAvailable:   ${Math.round(free * 1048576)} kB\nHugePages_Total:       0\nHugePages_Free:        0\nHugepagesize:       2048 kB\n`); h.ram(30.9);
  put('proc/spl/kstat/zfs/arcstats', '1 2\nname type data\nsize                            4    3972844544\n');
  put('var/local/emhttp/var.ini', 'version="7.4.1"\nNAME="Testturm"\n'); put('var/local/emhttp/disks.ini', '["disk1"]\nname="disk1"\ntype="Data"\nfsStatus="Mounted"\nfsSize="17576000000"\nfsFree="2000000000"\ntemp="26"\n["cache"]\nname="cache"\ntype="Cache"\nfsStatus="Mounted"\nfsSize="973000000"\nfsFree="154000000"\ntemp="47"\n');
  const mem = (g, gb) => put(`sys/fs/cgroup/${g}/memory.stat`, `anon ${Math.round(gb * 2 ** 30)}\nshmem 0\nkernel 0\nslab_reclaimable 0\n`);
  mem('docker', 21); mem('polyseat-unraid-workloads', 10.2); mem('docker/aa11', 5); mem('docker/bb22', 4);
  /* So many seconds of processor time more, for a container and for whatever it is a part of. */
  const used = {}; h.work = (g, s) => { for (const x of [g, ...g.includes('/') ? [g.split('/')[0]] : [], '.']) { used[x] = (used[x] || 5000) + s; put(`sys/fs/cgroup/${x}/cpu.stat`, `usage_usec ${Math.round(used[x] * 1e6)}\nuser_usec 1\nsystem_usec 1\n`); } }; for (const g of ['docker/aa11', 'docker/bb22', 'polyseat-unraid-workloads']) h.work(g, 0);
  /* What the kernel holds a control group to, and what a test wants it to say. */
  const group = (g, f) => `sys/fs/cgroup/${g}/cpu.${f}`; h.quota = (g, f) => existsSync(at(group(g, f))) ? readFileSync(at(group(g, f)), 'utf8').trim() : null; h.hold = (g, f, text) => writeFileSync(at(group(g, f)), `${text}\n`);
  h.hold('docker/aa11', 'max', 'max 100000'); h.hold('docker/bb22', 'max', '1800000 100000'); h.hold('polyseat-unraid-workloads', 'max', 'max 100000');
  /* A container that was started again is another one with the same name. */
  h.containers = { aa11: 'medien', bb22: 'modell-server' }; h.anew = (old, id, max) => { h.containers = Object.fromEntries(Object.entries(h.containers).map(([i, n]) => [i === old ? id : i, n])); rmSync(at(`sys/fs/cgroup/docker/${old}`), { recursive: true }); mem(`docker/${id}`, 4); h.work(`docker/${id}`, 0); h.hold(`docker/${id}`, 'max', max); };
  put('sys/bus/pci/devices/0000:01:00.0/vendor', '0x10de\n'); put('sys/bus/pci/devices/0000:01:00.0/class', '0x030000\n'); mkdirSync(at('drivers/nvidia'), { recursive: true }); mkdirSync(at('drivers/vfio-pci'), { recursive: true });
  h.driver = n => { drop('sys/bus/pci/devices/0000:01:00.0/driver'); symlinkSync(at(`drivers/${n}`), at('sys/bus/pci/devices/0000:01:00.0/driver')); }; h.driver('nvidia'); mkdirSync(at('var/run/gpu-holds'), { recursive: true });
  put('usr/bin/nvidia-smi', `#!/bin/bash\nfrom=$EPOCHREALTIME\necho "NVIDIA GeForce RTX 5070 Ti, 58, 97, 235.6, 250.00, 12800, 16303, 2647"\necho "$from $EPOCHREALTIME" >> ${at('smi.log')}\nulimit -v > ${at('smi.limit')}\n`, 0o755); h.asked = () => existsSync(at('smi.log')) ? readFileSync(at('smi.log'), 'utf8').trim().split('\n').map(l => l.split(' ').map(x => Math.round(x.replace(',', '.') * 1000))) : [];
  /* From when to when the controller moved the card, and every nvidia-smi that ran meanwhile: the real one refuses a session then. */
  h.moves = []; h.clashes = () => h.asked().flatMap(([a, b]) => h.moves.filter(([c, d]) => a < d && b > c).map(([c, d]) => `from ${a - c} to ${b - c} ms of ${d - c}`)); const settled = () => { const m = h.moves.at(-1); if (m) m[1] = Math.min(m[1], Date.now()); };

  // ---------------------------------------------------------------- the controller
  mkdirSync(at(RUN), { recursive: true }); put(`${RUN}/lock`, ''); put('proc/locks', ''); mkdirSync(at('var/log/polyseat-unraid'), { recursive: true }); const LOG = at('var/log/polyseat-unraid/polyseat-unraid.log'); writeFileSync(LOG, '');
  h.lock = on => { h.held = on; const m = statSync(at(`${RUN}/lock`)), hex = n => n.toString(16).padStart(2, '0'); put('proc/locks', on ? `1: FLOCK  ADVISORY  WRITE 4711 ${hex(m.dev >> 8 & 0xfff)}:${hex(m.dev >>> 12 & 0xfff00 | m.dev & 0xff)}:${m.ino} 0 EOF\n` : ''); };
  h.say = (t, l = 'info') => appendFileSync(LOG, `2026-12-24T00:00:00Z [${l}] ${t}\n`); h.last = { reason: 'stop-requested', clean: true, recovered: false, ended_at: now() - 9000 }; h.rest = 'idle';
  h.pace = 250; // how long a step of the controller takes
  h.ctl = {
    async 'play-status'() { return h.rest === 'idle' ? [2, { state: 'idle', last_end: h.last }] : [1, { state: h.rest, reason: 'no-clean-stop', last_end: h.last }]; },
    async 'play-start'() {
      h.moves.push([Date.now(), Infinity]); if (h.refuse) settled(); if (h.refuse) return [6, `2026-12-24T00:00:00Z [info] checks\n2026-12-24T00:00:00Z [error] ${h.refuse}\n`];
      h.lock(true); await wait(h.pace); h.say('gpu: stopping the containers that share the card'); await wait(h.pace); put(`${RUN}/owner-approval.json`, { issued_at: now(), expires_at: now() + 36000, play_gpu: 'nvidia' }); put('var/run/gpu-holds/polyseat-play', ''); h.say('play-start: session launched (detached)');
      (async () => { await wait(h.pace); if (h.dies) { for (const t of h.dies) h.say(t, 'error'); return h.down(h.wreck); } h.say('service started and healthy'); await wait(h.pace); h.up(); h.say('polyseatd: up at'); if (h.auto !== false) h.seatUp('seat1'); })(); return [0, 'launched\n'];
    },
    /* One that is not up yet takes no plain stop. With --wait the controller asks again and again, until it is gone. */
    async 'play-stop'(_, limit) {
      const up = () => existsSync(at(`${RUN}/polyseatd-status.json`)); if (!up() && !limit) return [3, '2026-12-24T00:00:00Z [error] no polyseatd session is running\n'];
      while (!up()) { if (!h.held) return [0, '']; put(`${RUN}/polyseatd-stop`, ''); await wait(100); }
      put(`${RUN}/play-end-reason`, 'stop-requested'); const end = (async () => { await wait(h.pace); h.say('play phase: clean stop'); await wait(h.pace); h.say('play: LXC state of the session removed'); h.down(); })(); if (limit) await end; return [0, ''];
    },
    async 'play-extend'(m) { const a = JSON.parse(readFileSync(at(`${RUN}/owner-approval.json`))); a.expires_at += m * 60; put(`${RUN}/owner-approval.json`, a); return [0, `fine\n${JSON.stringify({ ok: true, expires_at: a.expires_at })}\n`]; },
    async 'play-recover'() { h.rest = 'idle'; return [0, '']; },
  };
  h.up = () => { settled(); mkdirSync(at('sys/fs/cgroup/polyseat-unraid-canary'), { recursive: true }); if (!h.running) h.hold('polyseat-unraid-canary', 'weight', 100); drop(`${RUN}/polyseatd-stop`); put(`${RUN}/polyseatd-status.json`, { alive: true, gpu_mode: 'nvidia', expires_at: now() + 36000 }); h.running = true; };
  h.down = (rest = 'idle') => { settled(); for (const s of Object.keys(h.seats)) { h.seats[s].state = 'stopped'; drop(`seatio/${s}.json`); drop(`${seatRoot(s)}/home/player/.local/share/polyseat/session.json`); } for (const f of ['polyseatd-status.json', 'owner-approval.json', 'play-end-reason', 'polyseatd-stop']) drop(`${RUN}/${f}`); drop('var/run/gpu-holds/polyseat-play'); rmSync(at('sys/fs/cgroup/polyseat-unraid-canary'), { recursive: true, force: true }); h.running = false; h.open = null; h.rest = rest; h.last = { ...h.last, ended_at: now() }; h.lock(false); };
  /* A session somebody else started, for instance in Unraid's own page. */
  h.session = (more = {}) => { h.lock(true); put(`${RUN}/owner-approval.json`, { issued_at: now() - 6000, expires_at: now() + 20000, play_gpu: 'nvidia', ...more }); h.up(); };
  const socket = async (p, on) => { const s = createServer((q, r) => { let b = ''; q.on('data', d => { b += d; }); q.on('end', () => on(q, r, b)); }); mkdirSync(dirname(at(p)), { recursive: true }); drop(p); await new Promise(d => s.listen(at(p), d)); h.closed.push(() => { s.closeAllConnections(); s.close(); }); return s; };
  await socket('ctl.sock', async (q, r, b) => { const [verb, ...args] = b.trim().split(' '); h.calls.push([verb, ...args]); const [code, out] = await (h.ctl[verb] || (async () => [2, 'unknown']))(...args.map(Number)); r.end(`${code}\n${typeof out === 'string' ? out : JSON.stringify(out) + '\n'}`); });
  // It says "play-extend" so that the board offers it.
  put('usr/local/emhttp/plugins/polyseat-unraid/scripts/polyseatctl', `#!/bin/bash\n# play-extend\nout=$(curl -s --max-time 20 --unix-socket '${at('ctl.sock')}' --data-binary "$*" http://ctl/) || exit 9\ncode=\${out%%$'\\n'*}; rest=\${out#*$'\\n'}\nif [ "$code" = 0 ] || [ "\${rest:0:1}" = "{" ]; then printf '%s\\n' "$rest"; else printf '%s\\n' "$rest" >&2; fi\nexit "$code"\n`, 0o755);

  // ---------------------------------------------------------------- seats and polyseatd
  const { key, cert } = certificate(), secret = randomBytes(32); h.uuid = 'A1B2C3D4-0000-4000-8000-ABCDEF012345';
  put(`${DATA}/polyseatd/tls/cert.pem`, cert); put(`${DATA}/polyseatd/credentials.json`, { session_key: secret.toString('base64') }); h.seats = {}; h.pending = {}; h.pins = [];
  for (const [n, auto] of [['seat1', true], ['seat2', false]]) {
    const label = `Seat ${n.slice(4)}`; put(`${DATA}/polyseatd/seats/${n}.json`, { name: n, label, autostart: auto }); put(`${DATA}/polyseatd/secrets/${n}.json`, { sunshine_user: 'polyseat', sunshine_password: `geheim-${n}` });
    h.seats[n] = { name: n, label, state: 'stopped', autostart: auto, busy: '', progress: -1, sunshine: '', updates: { packages: n === 'seat2' ? 3 : 0, flatpaks: 0 }, addresses: { eth0: ['fe80::1', ip], eth1: ['192.168.77.40'] }, devices: n === 'seat1' ? ['Razer Razer Huntsman Elite', 'Razer Razer Huntsman Elite', 'Razer Razer Huntsman Elite Keyboard', 'Valve Software Steam Controller Puck Keyboard', 'Valve Software Steam Controller Puck Mouse', 'libvirtualhid Keyboard', 'polyseat:keys'].map((name, i) => ({ node: `event${i + 1}`, name })) : [] };
    const art = '/home/player/.local/share/polyseat/art'; put(`${seatRoot(n)}${art}/a.png`, png(200, 300, [255, 120, 60])); put(`${seatRoot(n)}${art}/b.png`, png(200, 300)); put(`${seatRoot(n)}/home/player/.config/sunshine/credentials/cacert.pem`, cert);
    put(`${seatRoot(n)}/home/player/.config/sunshine/apps.json`, { env: { PATH: '$(PATH):$(HOME)/.local/bin', MANGOHUD: '1' }, apps: [{ name: 'Desktop', 'image-path': 'desktop.png' }, { name: 'GTA VI', 'image-path': `${art}/a.png`, 'prep-cmd': [{ do: 'polyseat-resize', undo: '' }], detached: ['setsid /usr/local/bin/polyseat-game run gta \'6\''] }, { name: 'Lutris', 'image-path': `${art}/b.png`, detached: ['setsid lutris'] }] });
    put(`${seatRoot(n)}/home/player/.config/sunshine/sunshine_state.json`, { root: { uniqueid: h.uuid, named_devices: [{ name: 'SHIELDAndroidTV', uuid: 'c1', enabled: true }, ...(n === 'seat1' ? [{ name: 'Surface', uuid: 'c2', enabled: true }, { name: 'TabS9', uuid: 'c3', enabled: true }] : [])] } });
  }
  /* Which Sunshine a seat has, where pacman keeps that. From the build 1.3 on two devices can have the picture. */
  h.sunshine = (n, version) => { const all = `${seatRoot(n)}/var/lib/pacman/local`; rmSync(at(all), { recursive: true, force: true }); put(`${all}/sunshine-${version}/desc`, ''); }; h.sunshine('seat1', '2026.914.233613-1.2'); h.sunshine('seat2', '2026.914.233613-1.2');
  /* What the seats' Sunshine has open: the number of an entry, 0: none, null: it does not answer. */
  h.open = null; h.entry = n => h.id(n, { 'GTA VI': '/home/player/.local/share/polyseat/art/a.png', Lutris: '/home/player/.local/share/polyseat/art/b.png' }[n]);
  /* What the seat shows: seat('seat1', {peer, windows, game, output}); session: the entry Sunshine started, null: the note about it is gone. */
  h.show = (n, patch, session) => { const f = `seatio/${n}.json`, old = existsSync(at(f)) ? JSON.parse(readFileSync(at(f))) : { run: 1000 + (h.runs = (h.runs || 0) + 1), peer: null, windows: [], output: [1920, 1080, 60000], game: null }; put(f, { ...old, ...patch }); const s = `${seatRoot(n)}/home/player/.local/share/polyseat/session.json`; if (session) h.open = h.entry(session.app); if (session === null) drop(s); else if (session) put(s, { width: 3840, height: 2160, fps: 60, hdr: '1', client: 'SHIELDAndroidTV', started: new Date().toISOString().replace(/\.\d+/, ''), ...session }); };
  h.seatUp = n => { h.seats[n].state = 'starting'; setTimeout(() => { if (h.seats[n].state !== 'starting') return; Object.assign(h.seats[n], { state: 'running', sunshine: 'active' }); h.open ??= 0; mem(`polyseat-unraid-canary/daemon/lxc.payload.${n}`, 6); h.show(n, {}); }, h.pace); };
  /* The devices of a seat: [its file, the number, the place the kernel has for it, its name, the number of the file]. The next one may get the file and the number, but never the place. */
  h.nodes = (n, ...all) => { for (const [file, minor, place, name] of all) { const link = `sys/dev/char/13:${minor}`; drop(link); mkdirSync(dirname(at(link)), { recursive: true }); symlinkSync(`../../devices/virtual/input/${place}/${file}`, at(link)); put(`sys/class/input/${file}/device/name`, `${name}\n`); } h.show(n, { nodes: all.map(([file, minor, , , number = 0]) => [`/dev/input/${file}`, 13, minor, number]) }); };
  /* What programs made through /dev/uhid: [its name, its files]. To have one in a seat its place is `../misc/uhid/${id}/input/input31`. */
  h.made = (...all) => { const top = 'sys/devices/virtual/misc/uhid'; rmSync(at(top), { recursive: true, force: true }); put(`${top}/dev`, '10:239\n'); mkdirSync(at(`${top}/power`), { recursive: true }); for (const [id, ...files] of all) { mkdirSync(at(`${top}/${id}/hidraw`), { recursive: true }); for (const f of files) { mkdirSync(at(`${top}/${id}/input/input31/${f}`), { recursive: true }); put(`sys/class/input/${f}/device/name`, 'Wireless Controller\n'); } } };
  /* Who has that open, seat by seat and '': anybody else. How often that was asked. Polyseat's note about it, which is there while it runs. */
  h.holds = all => put('seatio/open.json', all); h.sought = () => existsSync(at('seatio/open.log')) ? readFileSync(at('seatio/open.log'), 'utf8').trim().split('\n').map(JSON.parse) : []; const NOTE = 'run/polyseat/uhid-owners.json'; h.note = (...v) => { if (!v.length) return existsSync(at(NOTE)) ? JSON.parse(readFileSync(at(NOTE), 'utf8')) : null; if (v[0] === null) drop(NOTE); else put(NOTE, v[0]); }; h.watched = on => on ? put('run/polyseat/uhid-observer.json', { pid: 1, horizon: 0 }) : drop('run/polyseat/uhid-observer.json');
  /* How long the pictures of a program took, one after the other. It is only read if the seat has timing: {on, limit}. bound: its
     start command has a limit of its own. */
  h.frames = (n, program, times, bound = false) => appendFileSync(at(`seatio/${n}.frames`), `${JSON.stringify([program, times, bound])}\n`);
  /* What was done to a seat, and what it runs of the board's own to find what was added to Steam. */
  const all = n => existsSync(at(`seatio/${n}.log`)) ? readFileSync(at(`seatio/${n}.log`), 'utf8').trim().split('\n').map(JSON.parse) : [], look = x => x[0] === 'exec' && x[1].startsWith('exec python3 -I -c '); h.told = n => all(n).filter(x => !look(x)); h.looks = n => all(n).filter(look).map(x => x[1]); mkdirSync(at('seatio'), { recursive: true });
  const daemon = createTls({ key, cert }, (q, r) => {
    let b = ''; q.on('data', d => { b += d; }); q.on('end', () => {
      const say = (c, v) => { r.writeHead(c, { 'Content-Type': 'application/json' }); r.end(JSON.stringify(v)); }, [, payload, sig] = /polyseat_session=([^.]+)\.(.+)/.exec(q.headers.cookie || '') || [];
      h.web.push(`${q.method} ${q.url}`); if (!payload || createHmac('sha256', secret).update(payload).digest('base64url') !== sig || +payload.split(':')[0] < now()) return say(401, { error: 'login required' });
      if (q.headers.authorization) h.leak = q.headers;
      if (q.url === '/api/state') return say(200, h.running ? { seats: Object.values(h.seats) } : { ready: false, reason: 'incus' });
      const [, n, verb] = /^\/api\/seats\/([^/]+)\/(.+)$/.exec(q.url) || [], s = h.seats[n], j = b ? JSON.parse(b) : null; if (!s) return say(404, { error: 'no such seat' });
      if (verb === 'pending') return say(200, { supported: true, pairings: h.pending[n] || [] });
      if (verb === 'pair') { h.pins.push([n, j]); if (j.pin !== '4711') return say(409, { error: 'Pairing failed: wrong PIN' }); h.pending[n] = []; return say(200, { ok: true }); }
      if (verb === 'pending/discard') { h.pending[n] = (h.pending[n] || []).filter(x => x.id !== j.id); return say(200, {}); }
      if (verb === 'start') { h.seatUp(n); return say(202, {}); }
      if (verb === 'stop') { s.state = 'stopping'; setTimeout(() => { s.state = 'stopped'; s.sunshine = ''; h.open = null; drop(`seatio/${n}.json`); }, h.pace); return say(202, {}); }
      // Taken on at once, and only afterwards done, or refused in the seat's own entry.
      if (verb === 'update-software') { Object.assign(s, { busy: "updating the seat's software", error: undefined }); setTimeout(() => Object.assign(s, { busy: undefined, ...(h.balks ? { error: h.balks } : { updates: { packages: 0, flatpaks: 0 } }) }), h.drags || 6 * h.pace); return say(202, {}); }
      say(verb === 'unpair' ? 202 : 404, {});
    });
  });
  await new Promise(d => daemon.listen(0, '127.0.0.1', d)); h.closed.push(() => { daemon.closeAllConnections(); daemon.close(); }); put(`${RUN}/polyseatd.json`, { listen: `127.0.0.1:${daemon.address().port}`, state_dir: `/${DATA}/polyseatd`, idle_stop_minutes: 30 }); h.standby = m => put(`${RUN}/polyseatd.json`, { ...JSON.parse(readFileSync(at(`${RUN}/polyseatd.json`))), idle_stop_minutes: m });
  if (ip) {
    // What every Moonlight asks Sunshine, without a login.
    h.asks = 0; const info = createServer((q, r) => { h.asks++; if (h.open === null || q.url !== '/serverinfo') return q.socket.destroy(); r.setHeader('Content-Type', 'application/xml'); r.end(`<?xml version="1.0" encoding="utf-8"?>\n<root status_code="200"><hostname>Seat 1</hostname><currentgame>${h.open}</currentgame></root>`); });
    await new Promise((d, no) => { info.on('error', no); info.listen(47989, ip, d); }); h.closed.push(() => { info.closeAllConnections(); info.close(); });
    // Its own page, the way the board ends what it started. When the entry is closed every stream ends.
    const over = () => { h.show('seat1', { peer: null, game: null, windows: [] }, null); h.open = 0; };
    const sun = createTls({ key, cert }, (q, r) => { let b = ''; q.on('data', d => { b += d; }); q.on('end', () => {
      h.sun = [...(h.sun || []), [q.method, q.url, q.headers.authorization, b]]; if (q.headers.authorization !== `Basic ${Buffer.from('polyseat:geheim-seat1').toString('base64')}`) { r.writeHead(401); return r.end(); }
      if (q.url === '/api/apps/close') over();
      r.end('{"status":true}'); }); });
    await new Promise((d, no) => { sun.on('error', no); sun.listen(47990, ip, d); }); h.closed.push(() => { sun.closeAllConnections(); sun.close(); });
  }

  // ---------------------------------------------------------------- Docker and Home Assistant
  h.sharing = ['modell-server'];
  await socket('var/run/docker.sock', (q, r) => { const u = decodeURIComponent(q.url), all = Object.entries(h.containers).map(([Id, n]) => ({ Id, Names: [`/${n}`] })); r.setHeader('Content-Type', 'application/json'); r.end(JSON.stringify(u.includes('gpu-yield') ? all.filter(c => h.sharing.includes(c.Names[0].slice(1))) : all)); });
  const ha = createServer((q, r) => { let b = ''; q.on('data', d => { b += d; }); q.on('end', () => { h.home.push([q.method, q.url, q.headers.authorization, b && JSON.parse(b)]); if (q.headers.authorization !== 'Bearer geheim-token') { r.writeHead(401); return r.end(); } r.setHeader('Content-Type', 'application/json'); r.end(JSON.stringify(q.method === 'GET' ? [{ domain: 'light', services: {} }, { domain: 'notify', services: { mobile_app_tab: {}, mobile_app_handy: {}, notify: {} } }] : [])); }); });
  await new Promise(d => ha.listen(0, '127.0.0.1', d)); h.closed.push(() => { ha.closeAllConnections(); ha.close(); }); h.homeUrl = `http://127.0.0.1:${ha.address().port}`;

  // ---------------------------------------------------------------- what Unraid says about its own pages
  const SSL = 'boot/config/ssl/certs'; h.name = a => `${a.replaceAll('.', '-')}.${HASH}.myunraid.net`;
  /* bundle: a proper certificate, renewed: the next one, own: only the one Unraid made itself, or what the file is to say. */
  h.cert = c => { if (c === 'own') return drop(`${SSL}/certificate_bundle.pem`); put(`${SSL}/certificate_bundle.pem`, /^\w+$/.test(c) ? readFileSync(`${CERTS}/${c}.pem`) : c); };
  h.lan = (a, full = true) => put('var/local/emhttp/nginx.ini', `NGINX_LANIP="${a}"\nNGINX_LANIP6=""\nNGINX_LANNAME="Testturm"\nNGINX_LANMDNS="Testturm.local"\nNGINX_LANFQDN="${full ? h.name(a) : ''}"\nNGINX_CERTPATH="/${SSL}/certificate_bundle.pem"\n`);
  put(`${SSL}/Testturm_unraid_bundle.pem`, readFileSync(`${CERTS}/own.pem`)); h.cert('bundle'); h.lan(ip);

  // ---------------------------------------------------------------- the service, and a phone at home
  put('boot/config/plugins/polyseat-unraid/board/board.json', { schema: 1, ...config }); if (sleep) put(`${RUN}/board-sleep`, String(sleep)); const sock = h.sock = at(`${RUN}/board.sock`);
  h.start = () => { h.proc = spawn(binary, ['supervise', '--socket', sock, '--state', at('boot/config/plugins/polyseat-unraid/board'), '--port', PORT, '--log', at('var/log/polyseat-unraid/board.log'), '--root', h.root], { stdio: ['ignore', 'inherit', 'inherit'] }); h.proc.on('exit', c => { h.exit = c; }); };
  h.log = () => existsSync(at('var/log/polyseat-unraid/board.log')) ? readFileSync(at('var/log/polyseat-unraid/board.log'), 'utf8') : '';
  /* What the controller runs. */
  h.run = (verb, ...more) => new Promise(d => execFile(binary, [verb, '--socket', sock, ...more], (e, out, err) => d({ code: e ? e.code : 0, out, err: err.trim() }))); h.status = async () => JSON.parse((await h.run('status')).out || '{}'); h.invite = async () => JSON.parse((await h.run('invite')).out || '{}');
  h.url = `https://${h.name(ip)}:${PORT}`; h.join = async (code, name) => { const r = await fetch(`${h.url}/api/join`, { method: 'POST', body: JSON.stringify({ code, name }) }); return [r.status, await r.json()]; };
  h.device = async name => (await h.join((await h.invite()).code, name))[1];
  /* The key of a helper, the way a Windows PC gets it. */
  h.helper = async id => { const [, { line }] = await h.do('helper_line', { id }), url = /^irm '([^']+)' \| iex$/.exec(line)[1]; return /'([\w-]{43})'/.exec(await (await fetch(url)).text())[1]; };

  h.from = key => (p, o = {}) => fetch(h.url + p, { ...o, headers: { ...(key && { Authorization: `Bearer ${key}` }), ...o.headers } }); h.get = (p, o) => h.from(h.key)(p, o); h.state = async () => (await h.get('/api/state')).json();
  h.do = async (what, args = {}, key = h.key) => { const r = await h.from(key)('/api/do', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ do: what, ...args }) }); return [r.status, await r.json()]; };
  /* The page's touchpad. got: everything it heard. */
  h.pad = (seat, key = h.key) => { const s = new WebSocket(`${h.url.replace('https', 'wss')}/api/remote?seat=${seat}`, ['board', key]); s.got = []; s.onmessage = e => s.got.push(JSON.parse(e.data)); s.onerror = () => { s.failed = true; }; s.onclose = () => { s.closed = true; }; s.say = m => s.send(JSON.stringify(m)); h.closed.push(() => s.close()); return s; };
  /* The page's own way to hear things. seen: every state of a section, in order. */
  h.watch = async (key = h.key) => {
    const w = { S: {}, seen: {}, hello: null, beats: 0 }, c = new AbortController(); h.eyes.push(w); const r = await h.from(key)('/api/events', { signal: c.signal }); w.stop = () => c.abort(); w.status = r.status;
    (async () => { let t = ''; const d = new TextDecoder(); try { for await (const x of r.body) { t += d.decode(x, { stream: true }); for (let i; (i = t.indexOf('\n\n')) >= 0; t = t.slice(i + 2)) { const m = t.slice(0, i), data = /^data: (.*)$/m.exec(m)?.[1]; if (/^event: hello/m.test(m)) w.hello = JSON.parse(data); else if (/^event: beat/m.test(m)) w.beats++; else if (data) { const j = JSON.parse(data); Object.assign(w.S, j); for (const k in j) (w.seen[k] ||= []).push(j[k]); } } } } catch { /* closed */ } w.ended = true; })();
    h.closed.push(w.stop); return w;
  };
  h.close = async () => { if (h.proc && h.exit === undefined) { h.proc.kill('SIGTERM'); for (let i = 0; i < 40 && h.exit === undefined; i++) await wait(50); if (h.exit === undefined) h.proc.kill('SIGKILL'); } for (const f of h.closed) f(); if (space) execFileSync('umount', ['-l', at(DATA)]); rmSync(h.root, { recursive: true, force: true }); };
  h.cover = n => (~~(() => { let c = ~0; for (const x of Buffer.from(n)) { c ^= x; for (let i = 0; i < 8; i++) c = c >>> 1 ^ (c & 1 ? 0xedb88320 : 0); } return ~c; })()); h.id = (name, file) => Math.abs(h.cover(name + (file ? createHash('sha256').update(readFileSync(at(`${seatRoot('seat1')}${file}`))).digest('hex') : '')));
  const beat = setInterval(() => h.cpu(), 900); h.closed.push(() => clearInterval(beat));
  try {
    await before?.(h); h.start(); let s; for (let i = 0; i < 100; i++) { s = await h.status(); if (closed ? s.why && !/just started/.test(s.why) : s.url) break; await wait(30); }
    if (!closed) { if (!s.url) throw new Error(`the door stays closed: ${s.why}`); ({ id: h.me, key: h.key } = await h.device('Testhandy')); } return h;
  } catch (e) { await h.close(); throw e; }
}
