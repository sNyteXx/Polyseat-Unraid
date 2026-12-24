// The service with a real seat. Run it with real.sh, which says what this container has.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { host, wait } from './host.mjs';

const run = (...a) => execFileSync(a[0], a.slice(1), { encoding: 'utf8' }), t0 = Date.now(); let bad = 0;
const say = (what, v) => console.log(what.padEnd(46), typeof v === 'string' ? v : JSON.stringify(v));
const till = async (what, g, ms = 9000) => { const t = Date.now(); let v; for (; Date.now() - t < ms; await wait(30)) { try { v = await g(); } catch (e) { v = e.message; } if (v === true) return say(what, `ok, ${Date.now() - t} ms`); } bad++; say(what, `FAILED: ${JSON.stringify(v)}`); };

run('ip', 'link', 'set', 'lo', 'up'); run('ip', 'address', 'add', '10.77.0.1/32', 'dev', 'lo');
const h = await host({ binary: '/usr/local/bin/board', ip: '10.77.0.1', before: h => {
  // This time the processes, their groups and the controller's lock are real ones.
  h.cpu = () => {}; rmSync(h.at('proc'), { recursive: true }); mkdirSync(h.at('proc')); run('mount', '--rbind', '/proc', h.at('proc'));
  // Only a group without processes of its own can share out the processor among those below it.
  mkdirSync('/cg/rest'); for (const p of readFileSync('/cg/cgroup.procs', 'utf8').trim().split('\n')) writeFileSync('/cg/rest/cgroup.procs', p); mkdirSync('/cg/docker'); mkdirSync('/cg/workloads'); for (const g of ['/cg', '/cg/docker']) writeFileSync(`${g}/cgroup.subtree_control`, '+cpu'); for (const id of Object.keys(h.containers)) mkdirSync(`/cg/docker/${id}`);
  for (const [real, n] of [['polyseat', 'polyseat-unraid-canary'], ['docker', 'docker'], ['workloads', 'polyseat-unraid-workloads']]) { const g = h.at(`sys/fs/cgroup/${n}`); rmSync(g, { recursive: true, force: true }); mkdirSync(g, { recursive: true }); run('mount', '--rbind', `/cg/${real}`, g); }
  h.lock = on => { h.holder?.kill('SIGKILL'); h.holder = on ? spawn('flock', ['--no-fork', h.at('var/run/polyseat-unraid/lock'), 'sleep', '600']) : null; };
  const f = 'mnt/cache/polyseat/incus/incus/storage-pools/default/containers/seat1/rootfs/home/player/.config/sunshine/apps.json', a = JSON.parse(readFileSync(h.at(f)));
  a.env = { MANGOHUD: '1', PATH: '$(PATH):$(HOME)/.local/bin', SHIM: '/usr/$LIB/x.so' };
  a.apps.push({ name: 'Ordner', 'prep-cmd': [{ do: 'mkdir "/tmp/a folder"' }] },
    { name: "Terminal; echo 'x', \"y\"", 'prep-cmd': [{ do: 'touch /tmp/before', undo: 'rm /tmp/before' }], 'working-dir': '/tmp/a folder', detached: ['foot --title "Eins, zwei; drei" sh', 'sh -c "exec > /tmp/started; ls /tmp/before; printenv SUNSHINE_APP_NAME MANGOHUD SHIM PATH; pwd"'] },
    { name: 'Zweites', detached: ['foot --app-id zwei'] }, { name: 'Spiel', detached: ['setsid steam reaper SteamLaunch AppId=413080 -- game plain stubborn'] }); h.put(f, a);
} });
const sway = () => +run('pgrep', '-xo', 'sway'), inSeat = p => { try { return readFileSync(`/proc/${sway()}/root${p}`, 'utf8'); } catch { return ''; } };
const w = await h.watch(), seat = () => w.S.seats?.[0], app = n => w.S.games.seat1.games.find(g => g.n.startsWith(n)).id, start = n => h.do('launch', { seat: 'seat1', app: app(n) });
const memory = () => { const s = readFileSync(`/proc/${run('pgrep', '-P', String(h.proc.pid)).trim().split('\n')[0]}/status`, 'utf8'), k = n => (new RegExp(`${n}:\\s+(\\d+)`).exec(s)[1] / 1024).toFixed(1); return `own ${k('RssAnon')} MB, program file ${k('RssFile')} MB, shared ${k('RssShmem')} MB, highest ${k('VmHWM')} MB, ${/Threads:\s+(\d+)/.exec(s)[1]} threads`; };

await till('idle', () => w.S.play?.state === 'idle'); say('memory, idle', memory()); h.session(); h.lock(true); Object.assign(h.seats.seat1, { state: 'running', sunshine: 'active' });
await till('the board finds the real sway', () => seat()?.ready === true && seat().out?.w === 1280); say('its screen', seat().out);

await start('Ordner'); await till('a folder with a space', () => existsSync(`/proc/${sway()}/root/tmp/a folder`));
await start('Terminal'); await till('a terminal with a difficult name', () => seat().windows.length === 1 && seat().windows[0].t === 'Eins, zwei; drei');
await till('started as Sunshine would do it', () => /^\/tmp\/before\nTerminal; echo 'x', "y"\n1\n\/usr\/\$LIB\/x\.so\n[^\n]*:\/[^\n]*\/\.local\/bin\n\/tmp\/a folder\n$/.test(inSeat('/tmp/started')) || inSeat('/tmp/started'));

const pad = h.pad('seat1'), key = (k, ...more) => { pad.say(['k', k, true]); for (const m of more) pad.say(m); pad.say(['k', k, false]); }; await till('the remote', () => pad.got[0]?.ok === true);
pad.say(['t', 'echo "Grüße vom Handy: 100 % & {ok}" > /tmp/typed']); key('Enter'); await till('typing arrives, with umlauts', () => inSeat('/tmp/typed') === 'Grüße vom Handy: 100 % & {ok}\n');
pad.say(['t', 'cat > /tmp/cat; echo ended > /tmp/ended']); key('Enter'); await wait(300); key('Ctrl', ['t', 'D']); await till('Ctrl and a capital D is Ctrl+D', () => inSeat('/tmp/ended') === 'ended\n');
for (let i = 0; i < 30; i++) { pad.say(['m', 12, 7]); await wait(8); } key('F5'); pad.say(['b', 'l', true]); pad.say(['b', 'l', false]); pad.say(['p']); await till('the pointer is accepted', () => pad.got.length >= 2 && pad.got.every(x => x.ok));
for (const width of [640, 1280]) { const t = performance.now(), r = await h.get(`/api/shot?seat=seat1&w=${width}`), b = Buffer.from(await r.arrayBuffer()); writeFileSync(`/out/shot-${width}.jpg`, b); if (r.status !== 200) bad++; say(`a picture ${width} wide`, `${r.status}, ${b.length} bytes, ${Math.round(performance.now() - t)} ms`); }
say('memory, with remote and picture', memory());

await start('Zweites'); await till('a second window has the focus', () => seat().windows.length === 2 && seat().windows.find(x => x.f)?.a === 'zwei'); const [one, two] = ['foot', 'zwei'].map(a => seat().windows.find(x => x.a === a).id);
await h.do('focus', { seat: 'seat1', id: one }); await till('the first one comes to the front', () => seat().windows.find(x => x.f)?.id === one); await h.do('close_window', { seat: 'seat1', id: two }); await till('the second one is closed', () => seat().windows.length === 1);
await start('Spiel'); await till('a game is seen', () => !!seat().game); say('as', seat().game);

// A container and the workloads want more than there is, and somebody watches: only then Sunshine has this port.
const work = [['docker/aa11', 3], ['workloads', 1]].map(([g, n]) => spawn('sh', ['-c', `echo $$ > /cg/${g}/cgroup.procs; for i in $(seq ${n}); do while :; do :; done & done; wait`], { detached: true }));
const cores = async g => { const now = () => +/usage_usec (\d+)/.exec(readFileSync(`/cg/${g}/cpu.stat`, 'utf8'))[1], t = performance.now(), a = now(); await wait(1500); return (now() - a) / (performance.now() - t) / 1000; }, set = (g, f) => readFileSync(`/cg/${g}/cpu.${f}`, 'utf8').trim(), held = () => [set('polyseat', 'weight'), set('docker/aa11', 'max'), set('workloads', 'max')], usual = ['100', 'max 100000', 'max 100000'], less = ['2000', '10000 10000', '40000 10000'], is = (what, a, b) => till(what, () => JSON.stringify(a()) === JSON.stringify(b) || a(), 12000);
for (const who of ['»medien«', 'der Dev-Container']) await h.do('quiet', { who, on: true }); const free = await cores('docker/aa11'); await is('nobody has to wait yet', held, usual);
const sun = spawn('nsenter', ['-t', String(sway()), '-n', process.execPath, '-e', 'require("dgram").createSocket("udp4").bind(47998)']); await is('while somebody plays the kernel knows who comes first', held, less);
const slow = await cores('docker/aa11'); say('a container with three loops, in cores', `${free.toFixed(2)}, then ${slow.toFixed(2)}`); if (free < 1.3 || slow > 1.1 || slow < 0.6) { bad++; say('that is not one core', 'FAILED'); }
process.kill(+run('pgrep', '-P', String(h.proc.pid)).trim().split('\n')[0], 'SIGKILL'); await wait(500); await is('nothing is lost with a service that is killed', held, less); sun.kill(); await is('and all of it is taken back by the next one', held, usual); const again = await h.watch(); Object.assign(w, { S: again.S }); w.stop = again.stop; await till('which knows the seat', () => seat()?.ready === true && !!seat().game); work.forEach(p => process.kill(-p.pid, 'SIGKILL'));

const t1 = Date.now(), k = await h.do('kill_game', { seat: 'seat1' }); say('ending a stubborn game', `${JSON.stringify(k)} after ${Date.now() - t1} ms`); await till('it is gone', () => seat().game === null);
await till('steam still runs', () => readdirSync('/proc').filter(p => /^\d+$/.test(p)).some(p => { try { return readFileSync(`/proc/${p}/comm`, 'utf8') === 'steam\n'; } catch { return false; } }));

pad.close(); const old = sway(); run('pkill', '-x', 'sway'); await till('sway starts again and is found again', () => sway() !== old && seat().windows.length === 0 && seat().out?.w === 1280, 15000); await till('a picture of the new one', async () => (await h.get('/api/shot?seat=seat1&w=640')).status === 200);
await wait(12500); say('memory, 12 s after the last look', memory()); w.stop(); await wait(300); say('the log', `\n${h.log().split('\n').slice(-14).join('\n')}`); console.log(bad ? `${bad} FAILED` : 'all good', `${((Date.now() - t0) / 1000).toFixed(0)} s`); process.exit(bad ? 1 : 0);
