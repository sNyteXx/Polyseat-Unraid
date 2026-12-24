// Uses the app the way a person does, in a real browser against stage.mjs, and looks at what reaches the service.
//
//   PLAYWRIGHT=<dir of playwright-core> CHROME=<headless chrome> node app.mjs [part of a test's name]
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { stage, CODE, KEY, ME } from './stage.mjs';

const { chromium } = await import(process.env.PLAYWRIGHT ? pathToFileURL(join(process.env.PLAYWRIGHT, 'index.mjs')).href : 'playwright-core');
const wait = ms => new Promise(r => setTimeout(r, ms));
let bad = 0, good = 0;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/* One phone with one stage. t.is(name, got, wanted) counts; t.till(name, fn) waits until something is so.
   stranger: a phone that is not connected yet. */
async function phone(tag, { name = 'idle', w = 412, h = 835, sw = false, init = null, seen = '', stranger = false } = {}) {
  const st = await stage({ name, live: false }), b = await chromium.launch({ executablePath: process.env.CHROME, args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'] });
  const c = await b.newContext({ viewport: { width: w, height: h }, hasTouch: true, isMobile: true, serviceWorkers: sw ? 'allow' : 'block', permissions: ['clipboard-read', 'clipboard-write', 'notifications'] }), p = await c.newPage(); p.setDefaultTimeout(4000);
  const say = (ok, n, x) => { ok ? good++ : bad++; if (!ok || process.env.LOUD) console.log(`${ok ? 'ok  ' : 'FAIL'} ${tag}: ${n}${ok ? '' : ` ${JSON.stringify(x)}`}`); };
  p.on('pageerror', e => say(false, 'no error in the page', e.message)); p.on('console', m => m.type() === 'error' && !/Failed to load resource|ERR_|WebSocket connection/.test(m.text()) && say(false, 'no error in the console', m.text()));
  // Without a graphics card the chip's picture alone would keep the machine busy. How it looks is checked elsewhere.
  await p.addInitScript(() => { const g = HTMLCanvasElement.prototype.getContext; HTMLCanvasElement.prototype.getContext = function (k, ...x) { return k === 'webgl2' ? null : g.call(this, k, ...x); }; window.shook = []; navigator.vibrate = x => { shook.push(x); return true; }; });
  if (!stranger) await p.addInitScript(k => { localStorage.pass = k; }, KEY);
  if (init) await p.addInitScript(init);
  await p.goto(st.url + seen, { waitUntil: 'load' });
  await p.evaluate(() => Object.defineProperty(document.querySelector('canvas')._chip, 'seen', { get: () => false, set() {} }));
  const t = {
    st, p, c, is: (n, got, want = true) => say(same(got, want), n, { got, want }),
    till: async (n, f, ms = 4000) => { const t0 = Date.now(); let v; while (Date.now() - t0 < ms) { try { v = await f(); } catch (e) { v = e.message.split('\n')[0]; } if (v === true) return say(true, n); await wait(40); } say(false, n, v); },
    text: s => p.locator(s).first().innerText().then(x => x.replace(/\u00a0/g, ' ')), calls: k => st.calls.filter(x => x.do === k), last: () => st.calls.at(-1),
    tap: (s, n = 0) => p.locator(s).nth(n).tap(),
    async hold(s, ms) { const l = p.locator(s).first(); await l.scrollIntoViewIfNeeded(); const r = await l.boundingBox(); await p.mouse.move(r.x + r.width / 2, r.y + r.height / 2); await p.mouse.down(); await wait(ms); await p.mouse.up(); },
    /* fingers: a list of paths [[x, y], ...] inside the element, all moving at once. */
    async fingers(s, paths, { step = 16, before = 0, stay = 0 } = {}) {
      const r = await p.locator(s).first().boundingBox(), cdp = t.cdp ||= await c.newCDPSession(p), at = i => paths.map((q, id) => { const [x, y] = q[Math.min(i, q.length - 1)]; return { x: r.x + x, y: r.y + y, id }; });
      await cdp.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: at(0) }); if (before) await wait(before);
      for (let i = 1; i < Math.max(...paths.map(q => q.length)); i++) { await wait(step); await cdp.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: at(i) }); }
      if (stay) await wait(stay); await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    },
    async done() { await b.close(); st.close(); },
  };
  t.there = (n = 'the page has the state') => t.till(n, () => p.evaluate(() => U.link === 'on' && !!S.play && !['', 'Polyseat'].includes(document.querySelector('.p-start h1').textContent)));
  await (stranger ? t.till('the page asks who it is', () => p.evaluate(() => !!document.querySelector('.gate') || U.link === 'on')) : t.there()); return t;
}
const line = (a, b, n) => Array.from({ length: n + 1 }, (_, i) => [a[0] + (b[0] - a[0]) * i / n, a[1] + (b[1] - a[1]) * i / n]);
const JOBS = { done: j => ({ ...j, done: true, steps: j.steps.map(s => ({ ...s, s: 'done' })) }) };

const TESTS = {
  async 'a new device gets in'(T) {
    const t = await T({ stranger: true }), box = t.p.locator('.gate input'); t.is('it is asked for a code', await t.text('.gate h1'), 'Dieses Gerät verbinden'); t.is('and sees nothing else', await t.p.evaluate(() => [Object.keys(S).length, $('.gate').contains(document.elementFromPoint(200, 600))]), [0, true]); await t.tap('.gate .pill'); await wait(100); t.is('an empty one is not sent', await t.text('.gate .err'), '');
    await box.fill('ABCD-EFGH'); await t.tap('.gate .pill'); await t.till('a wrong one is said', async () => await t.text('.gate .err') === 'Dieser Code stimmt nicht oder ist abgelaufen'); t.is('and can be corrected', await box.inputValue(), 'ABCD-EFGH'); await box.fill(`${CODE.slice(0, 4).toLowerCase()} ${CODE.slice(4)}`); await box.press('Enter'); await t.there('the right one lets it in'); t.is('the form is gone', await t.p.locator('.gate').count(), 0);
    t.is('it says what it is', [t.st.joined.length, /^\w[\w -]+$/.test(t.st.joined[0])], [1, true]); await t.till('it keeps its key, for the notifications, too', () => t.p.evaluate(async k => localStorage.pass === k && await (await (await caches.open('pass')).match('/pass'))?.text() === k, KEY)); await t.p.reload(); await t.there('and is known from then on'); t.is('without another code', t.st.joined.length, 1); await t.done();
    const l = await T({ stranger: true, seen: `#${CODE}` }); await l.there('the picture with the code needs no typing'); t.is('its code does not stay in the address', [l.p.url(), l.st.joined.length], [l.st.url, 1]); await l.p.goto(`${l.st.url}#${CODE}`); await l.till('a device that is in does not use up another one', async () => await l.text('.toast') === 'Dieses Gerät ist schon verbunden'); t.is('really not', l.st.joined.length, 1); await l.done();
    const o = await T({ stranger: true, seen: '#ABCDEFGH' }); await o.till('an old picture is of no use', async () => await o.text('.gate .err') === 'Dieser Code stimmt nicht oder ist abgelaufen'); o.st.closed = 'weg'; await o.p.locator('.gate input').fill(CODE); await o.tap('.gate .pill'); await o.till('a server that fails is not blamed on the code', async () => await o.text('.gate .err') === 'weg'); o.st.close(); await o.tap('.gate .pill'); await o.till('nor is a missing network', async () => /Bist du im WLAN zu Hause/.test(await o.text('.gate .err'))); await o.done();
  },
  async 'who may use the board'(T) {
    const t = await T(), row = id => `.p-system [data-key="${id}"]`, other = 'c0ffee000002'; await t.tap('.tabs button', 3); await t.till('everybody is listed', async () => same(await t.p.evaluate(() => $$('.p-system .list li').map(l => [$('b', l).textContent, $('small', l).textContent.replace(/am .*,/, 'am …,')])), [['Mein Handy', 'dieses Gerät'], ['Tablet', 'zuletzt am …, bekommt Meldungen'], ['Helfer am Surface', 'gerade da']]));
    await t.tap(`${row(other)} button`); await t.till('one opens', async () => await t.text('.sheet h1') === 'Tablet'); await t.p.locator('.f-key').fill('Tablet <i>'); await t.tap('[data-act=savekey]'); await t.till('another name', () => same(t.last(), { do: 'key_save', id: other, name: 'Tablet <i>' })); await t.till('is only a name', async () => await t.text(`${row(other)} b`) === 'Tablet <i>');
    await t.tap(`${row('c0ffee000003')} button`); await t.till('a helper has the name of its device', async () => await t.text('.sheet h1') === 'Helfer am Surface' && await t.p.locator('.f-key').count() === 0); await t.tap('[data-act=unkey]'); await t.till('taking one off asks', async () => /^Helfer am Surface trennen\?/.test(await t.text('.sheet p'))); await t.tap('.sheet .pill', 1); await t.till('and does it', () => same(t.last(), { do: 'key_remove', id: 'c0ffee000003' })); await t.till('it is gone', async () => await t.p.locator('.p-system .list li').count() === 2);
    await t.tap('[data-act=invite]'); await t.till('one more device', async () => await t.text('.sheet .code') === `${CODE.slice(0, 4)}-${CODE.slice(4)}`); t.is('gets a picture and something to type', [/192\.168\.1\.10:8443/.test(await t.text('.sheet p')), await t.p.evaluate(() => { const r = $('.qr').getBoundingClientRect(); return r.width > 180 && Math.abs(r.width - r.height) < 1 && $('.qr path').getAttribute('d').length > 500; })], [true, true]); const { keys } = t.st.state.set; t.st.set({ set: { ...t.st.state.set, keys: [...keys, { ...keys[0], id: 'c0ffee000009', name: 'Pixel' }] } }); await t.till('and is welcomed', async () => await t.text('.toast') === 'Pixel ist verbunden' && !await t.p.evaluate(() => $('.sheet').open));
    await t.tap('[data-act=invite]'); await t.till('while the next one is asked in', async () => await t.p.locator('.sheet .code').count() === 1); t.st.good = []; t.st.cut(); await t.till('a device that was taken off the list is asked for a code', async () => await t.p.locator('.gate').count() === 1, 6000); t.is('with nothing in front of it', await t.p.evaluate(() => $$('dialog[open]').length), 0); await t.p.locator('.gate input').fill(CODE); await t.tap('.gate .pill'); await t.there('and can come back');
    await t.tap(`${row(ME)} button`); await t.tap('[data-act=unkey]'); await t.till('it can also leave by itself', async () => /^Dieses Gerät trennen\?/.test(await t.text('.sheet p'))); await t.tap('.sheet .pill', 1); await t.till('at once', async () => await t.p.locator('.gate').count() === 1, 6000); t.is('for good', t.last(), { do: 'key_remove', id: ME }); await t.done();
  },
  async 'modes have to be held'(T) {
    const t = await T(); await t.hold('.m.polyseat', 250); t.is('a short press does nothing', t.st.calls, []); await t.till('but says how', async () => await t.text('.toast') === 'Gedrückt halten');
    await t.hold('.m.polyseat', 950); await t.till('holding starts Polyseat', () => same(t.last(), { do: 'mode', to: 'polyseat' })); t.is('once', t.st.calls.length, 1);
    await t.till('the job is shown', async () => /Pakete prüfen/.test(await t.text('.job b'))); t.is('nothing else can be started meanwhile', await t.p.locator('.m:not([disabled])').count(), 0);
    t.st.set({ job: { ...t.st.state.job, error: 'Der Container-Dienst antwortet nicht' } }); await t.till('an error is shown', async () => await t.text('.job .err') === 'Der Container-Dienst antwortet nicht');
    await t.tap('.job [data-act=dismiss]'); await t.till('and goes away', async () => await t.p.locator('.job').count() === 0); await t.done();
  },
  async 'one tap sends a game'(T) {
    const t = await T(); t.is('the first screen is the paired one that needs nobody', await t.text('.go.main'), 'Aufs Shield'); const id = t.st.state.games.seat1.games[2].id;
    await t.tap('.games button', 2); await t.tap('.go.main'); await t.till('the service gets it', () => same(t.last(), { do: 'go', device: 'shield', seat: 'seat1', app: id })); t.is('nothing before it', t.st.calls.length, 1);
    await t.till('the job is shown', async () => await t.text('.p-start h1') === 'GTA VI am Shield'); await t.tap('.tabs button', 3); await t.till('and stays in sight on the other pages', async () => /Pakete prüfen/.test(await t.text('.strip'))); await t.tap('.strip button');
    await t.till('one tap leads back', () => t.p.evaluate(() => U.tab === 'start')); t.st.set({ job: JOBS.done(t.st.state.job) }); await t.till('the end is said', async () => await t.text('.toast') === 'GTA VI am Shield: läuft'); await t.till('and cleared', () => t.calls('dismiss').length === 1);
    await t.tap('.go', 1); await t.till('another screen', () => t.last().device === 'surface'); t.st.set({ job: null }); await t.till('it comes first from now on', async () => await t.text('.go.main') === 'Aufs Surface');
    await t.p.reload(); await t.till('also after a reload', async () => await t.text('.go.main') === 'Aufs Surface'); t.is('the game started last is the first one', await t.p.evaluate(() => chosen(seat()).n), 'Astro Bot'); await t.done();
  },
  async 'a question from the service'(T) {
    const t = await T(); t.st.answers.go = d => d.force ? { job: 9 } : { code: 409, body: { ask: 'Auf Seat 1 läuft noch „Lutris“. Beenden?' } }; await t.tap('.go.main');
    await t.till('it is asked', async () => /läuft noch „Lutris“/.test(await t.text('.sheet p'))); await t.tap('.sheet .pill', 0); await t.till('no means no', async () => !await t.p.evaluate(() => document.querySelector('.sheet').open)); await wait(150); t.is('nothing is forced', t.calls('go').length, 1);
    await t.tap('.go.main'); await t.till('asked again', () => t.p.evaluate(() => document.querySelector('.sheet').open)); await t.tap('.sheet .pill', 1); await t.till('yes means yes', () => t.last().force === true); t.is('the rest is the same', t.last().device, 'shield');
    t.st.answers.go = { code: 409, body: { error: 'Der Server hat gerade zu wenig RAM frei' } }; await t.tap('.go.main'); await t.till('a refusal is said', async () => /zu wenig RAM/.test(await t.text('.toast.bad'))); await t.done();
  },
  async 'pairing'(T) {
    const t = await T({ name: 'pair' }); await t.till('the board asks for it', async () => /Ein neues Gerät möchte zu Seat 1/.test(await t.text('.note.hot'))); await t.tap('.note .pill'); await t.till('the page opens', async () => await t.text('.p-geraete h1') === 'Koppeln');
    await t.p.locator('.pname').fill('Beamer'); for (const k of ['4', '7', '1']) await t.tap(`.keys [data-v="${k}"]`); await t.tap('.keys [data-v=x]'); t.is('one digit back', await t.p.evaluate(() => U.pin), '47'); await t.st.set({ cpu: t.st.state.cpu }); t.is('the name stays while numbers come in', await t.p.locator('.pname').inputValue(), 'Beamer');
    t.st.answers.pair = { code: 409, body: { error: 'Die PIN stimmt nicht' } }; for (const k of ['0', '0']) await t.tap(`.keys [data-v="${k}"]`); await t.till('a wrong PIN is said', async () => /PIN stimmt nicht/.test(await t.text('.toast.bad'))); t.is('and gone', await t.p.evaluate(() => U.pin), '');
    delete t.st.answers.pair; for (const k of '4711') await t.tap(`.keys [data-v="${k}"]`); await t.till('the service gets it', () => same(t.last(), { do: 'pair', seat: 'seat1', pin: '4711', name: 'Beamer' })); await t.till('done', async () => await t.text('.p-geraete h1') === 'Geräte'); t.is('said', await t.text('.toast'), 'Beamer ist gekoppelt');
    t.st.set({ pair: [{ seat: 'seat2', id: 'p2', name: 'Pixel <i>', since: 0 }] }); await t.till('a name is text, not markup', async () => (await t.text('.p-geraete .sub')).startsWith('Pixel <i> möchte zu Seat 2')); await t.tap('[data-act=discard]'); await t.till('refused', () => same(t.last(), { do: 'pair_discard', seat: 'seat2', id: 'p2' })); await t.done();
  },
  async 'windows'(T) {
    const t = await T({ name: 'running' }); await t.tap('.srow button'); await t.till('the seat opens with its windows', () => t.p.evaluate(() => U.tab === 'seats' && $$('.win').length === 4)); t.is('titles are text, whatever is in them', await t.p.evaluate(() => $$('.win b').map(b => b.textContent).sort()), ['Firefox', 'GTA VI', 'Lutris', 'Steam']);
    await t.till('with a live picture', () => t.p.evaluate(() => /^blob:/.test($('.win.first img.shot')?.src || ''))); await t.tap('[data-win="21"] > div'); await t.till('a tap brings one to the front', () => same(t.last(), { do: 'focus', seat: 'seat1', id: 21 })); await t.till('without waiting for the seat', () => t.p.evaluate(() => $('.win.first').dataset.win === '21'), 400); await wait(300);
    const r = await t.p.locator('[data-win="40"]').boundingBox(); await t.p.mouse.move(r.x + 60, r.y + 14); await t.p.mouse.down(); await t.p.mouse.move(r.x + 60, r.y + 50, { steps: 4 }); await t.p.mouse.move(r.x + 60, r.y + 100, { steps: 4 }); await t.p.mouse.up(); await t.till('so does pulling it down', () => same(t.last(), { do: 'focus', seat: 'seat1', id: 40 })); await t.till('and it is in front', () => t.p.evaluate(() => $('.win.first').dataset.win === '40'));
    await t.tap('.win.first .x'); await t.till('closing asks first', async () => { const x = await t.text('.sheet p'); return /»Lutris« schließen/.test(x) || x; }); t.is('nothing yet', t.calls('close_window').length, 0); await t.tap('.sheet .pill', 1); await t.till('then closes', () => same(t.last(), { do: 'close_window', seat: 'seat1', id: 40 }));
    await wait(400); await t.tap('.win.first .pic'); await t.till('the front one opens large', () => t.p.evaluate(() => $('.big').open)); await t.p.locator('.big').tap(); await t.till('and closes', () => t.p.evaluate(() => !$('.big').open));
    await t.hold('[data-hold^=kill]', 950); await t.till('a hung game is ended', () => same(t.last(), { do: 'kill_game', seat: 'seat1' })); await t.hold('[data-hold^=restart]', 950); await t.till('the seat restarts', () => same(t.last(), { do: 'seat_restart', seat: 'seat1' }));
    t.st.set({ job: null }); await wait(100); await t.tap('.to button', 1); await t.till('the picture moves over', () => t.last().do === 'go'); t.is('without another game', t.last(), { do: 'go', device: 'surface', seat: 'seat1' }); await t.done();
  },
  async 'games of a running seat'(T) {
    const t = await T({ name: 'running', seen: '?p=seats' }); await t.till('the shortcut leads there', () => t.p.evaluate(() => U.tab === 'seats')); await t.tap('.views button', 1); await t.till('all entries', async () => await t.p.locator('.wall button').count() === t.st.state.games.seat1.games.length); t.is('the running one is marked', await t.text('.wall .on span:not(.pic)'), 'GTA VI');
    await t.tap('.wall button', 2); await t.till('one opens', async () => await t.text('.sheet h1') === 'Astro Bot'); t.is('where the picture is comes first', await t.text('.sheet .go.main'), 'Am Shield starten'); t.is('the name field does not call the keyboard', await t.p.evaluate(() => document.activeElement.className), 'sheet');
    await t.tap('.sheet .go.main'); await t.till('it starts there', () => t.last().do === 'launch' && t.last().app === t.st.state.games.seat1.games[2].id); await t.tap('.wall button', 4); await t.tap('.sheet .ways button', 1); await t.till('or elsewhere', () => t.last().do === 'go' && t.last().device === 'tablet');
    t.is('a name with markup is only a name', await t.p.evaluate(() => $$('.wall span:not(.pic)').at(-1).textContent), '<b>Böse</b> & "Söhne"'); await t.done();
  },
  async 'touchpad'(T) {
    const t = await T({ name: 'running' }); await t.tap('.tabs button', 1); await t.tap('.views button', 2); await t.till('it connects', async () => /Wischen bewegt/.test(await t.text('.glass p'))); const K = () => t.st.keys.splice(0), g = '.glass', sum = (k, i) => { const m = t.st.keys.filter(x => x[0] === k); return m.reduce((a, x) => a + x[i], 0); };
    await t.fingers(g, [line([60, 60], [200, 110], 12)]); await wait(120); t.is('a stroke moves', sum('m', 1) > 150 && sum('m', 2) > 50); t.is('and does not click', t.st.keys.filter(x => x[0] === 'b'), []); K();
    await t.fingers(g, [[[90, 90]]]); await wait(80); t.is('a tap clicks', K(), [['b', 'l', true], ['b', 'l', false]]); await wait(350);
    await t.fingers(g, [[[90, 90]], [[150, 90]]]); await wait(80); t.is('two fingers click right', K(), [['b', 'r', true], ['b', 'r', false]]); await wait(350);
    await t.fingers(g, [line([90, 200], [90, 80], 10), line([150, 200], [150, 80], 10)]); await wait(120); t.is('two fingers scroll', [sum('s', 2) > 40, t.st.keys.some(x => x[0] === 'b' || x[0] === 'm')], [true, false]); K(); await wait(350);
    await t.fingers(g, [[[90, 90]]]); await t.fingers(g, [line([92, 92], [180, 140], 10)], { before: 40 }); await wait(120); const d = K().filter(x => x[0] === 'b'); t.is('tap and hold drags', d, [['b', 'l', true], ['b', 'l', false], ['b', 'l', true], ['b', 'l', false]]);
    const box = t.p.locator('.type input'); await box.tap(); await t.p.keyboard.type('Hallo'); await wait(60); t.is('letters go over one by one', K(), [...'Hallo'].map(x => ['t', x]));
    await box.evaluate(e => { e.value = 'Halle Welt'; e.dispatchEvent(new InputEvent('input', { bubbles: true })); }); await wait(60); t.is('a correction replaces only what changed', K(), [['k', 'Backspace', true], ['k', 'Backspace', false], ['t', 'e Welt']]);
    await t.p.keyboard.press('Enter'); await wait(60); t.is('enter', [K(), await box.inputValue()], [[['k', 'Enter', true], ['k', 'Enter', false]], '']); await t.p.keyboard.press('Backspace'); await wait(60); t.is('deleting in an empty line', K(), [['k', 'Backspace', true], ['k', 'Backspace', false]]);
    await box.blur(); await t.tap('[data-lock=Ctrl]'); t.is('a modifier stays down', [K(), await t.p.locator('[data-lock=Ctrl]').getAttribute('aria-pressed')], [[['k', 'Ctrl', true]], 'true']); await box.tap(); await t.p.keyboard.type('c'); await wait(60); t.is('for one letter', K(), [['t', 'c'], ['k', 'Ctrl', false]]);
    await box.blur(); await t.tap('[data-press=Escape]'); await wait(60); t.is('a key', K(), [['k', 'Escape', true], ['k', 'Escape', false]]); await t.fingers('[data-press=Tab]', [[[20, 20]]], { stay: 260 }); await wait(60); t.is('a held key', K(), [['k', 'Tab', true], ['k', 'Tab', false]]);
    await box.tap(); await t.p.keyboard.type('€'); await t.till('what the seat cannot type is said', async () => /nicht tippen: €/.test(await t.text('.toast'))); await t.fingers('[data-button=r]', [[[30, 20]]], { stay: 60 }).catch(() => {}); await t.done();
  },
  async 'sleep and one hour more'(T) {
    const t = await T({ name: 'running' }); await t.tap('.pair .tile', 0); await t.tap('.sheet .tile', 1); await t.till('the timer is set', () => same(t.last(), { do: 'sleep', minutes: 60 })); await t.till('and shown', async () => /aus um/.test(await t.text('.pair .tile.lit'))); await t.tap('.pair .tile', 0); await t.tap('.sheet .pill.quiet'); await t.till('and off again', () => same(t.last(), { do: 'sleep', minutes: 0 }));
    const u = t.st.state.play.until; await t.tap('.pair .tile', 1); await t.till('one hour more', () => t.st.state.play.until === u + 3600); await t.till('said', async () => /^Verlängert bis/.test(await t.text('.toast')));
    t.st.set({ alerts: [{ k: 'end', lv: 1, t: 'Die Session endet in 14 Minuten', b: '' }, { k: 'ram', lv: 3, t: 'Nur noch 4,8 GB RAM frei', b: 'Seat 1 31 GB' }, { k: 'disk', lv: 2, t: 'Nur noch 11,0 GB Platz', b: '' }] }); await t.till('the worse warning stands first', async () => /4,8 GB/.test(await t.text('.note'))); t.is('all of them are there', await t.p.locator('.note').count(), 3); await t.tap('.note', 0); await t.till('a tap anywhere on it leads to the memory', () => t.p.evaluate(() => $('.app').dataset.tab === 'system')); await t.tap('.tabs button', 0); await t.tap('.note [data-act=extend]'); await t.till('the other one helps itself', () => t.calls('play_extend').length === 2); await t.done();
  },
  async 'how the last session ended'(T) {
    const t = await T(), sub = () => t.text('.p-start h1 + p'), calm = await sub(), end = (reason, words, ago, more = {}) => t.st.set({ play: { ...t.st.state.play, last: { reason, t: words, clean: true, at: Math.floor(Date.now() / 1000) - ago }, ...more } });
    end('memory-floor', 'Der RAM wurde knapp.', 300); await t.till('nobody asked for it, so it is said', async () => /^Um \d\d:\d\d beendet\. Der RAM wurde knapp\.$/.test(await sub())); end('stop-requested', 'Von Hand beendet.', 300); await t.till('what somebody did himself is not', async () => await sub() === calm); end('memory-floor', 'Der RAM wurde knapp.', 9000); await wait(120); t.is('nor what is long ago', await sub(), calm);
    end('memory-floor-hard', 'x', 60, { state: 'recover', reason: 'Der RAM war fast leer, deshalb ging alles sofort aus.' }); await t.till('a bad end says why', async () => /RAM war fast leer/.test(await t.text('.p-start .none'))); await t.tap('[data-act=recover]'); await t.till('and can be tidied up', () => same(t.last(), { do: 'play_recover' })); await t.done();
  },
  async 'devices'(T) {
    const t = await T(); await t.tap('.tabs button', 2); await t.tap('.p-geraete [data-id=surface]'); await t.till('one opens', async () => await t.text('.sheet h1') === 'Surface'); await t.tap('[data-act=line]'); await t.till('its helper has a line of its own', async () => new RegExp(`^irm 'https://.*/helper/windows\\.ps1\\?code=${CODE}' \\| iex$`).test(await t.text('.sheet code'))); t.is('for a device that is saved', t.st.calls.slice(-2).map(x => [x.do, x.id, x.by]), [['device_save', 'surface', 'helper'], ['helper_line', 'surface', undefined]]); await t.tap('[data-act=copy]'); await t.till('and can be copied', async () => await t.p.evaluate(() => navigator.clipboard.readText()) === await t.text('.sheet code')); await t.p.locator('.f-name').fill('Surface Pro'); t.st.set({ cpu: t.st.state.cpu }); await wait(60);
    await t.tap('.sheet [data-act=kind][data-v=pc]'); t.is('typed text survives', await t.p.locator('.f-name').inputValue(), 'Surface Pro'); await t.tap('.sheet [data-act=savedev]'); await t.till('it is saved', () => same(t.last(), { do: 'device_save', id: 'surface', name: 'Surface Pro', kind: 'pc', clients: ['Surface'], by: 'helper', addr: '', service: '' })); await t.till('and closes', () => t.p.evaluate(() => !$('.sheet').open));
    await t.tap('.p-geraete [data-id=shield]'); t.st.answers.device_test = { code: 409, body: { error: 'Am Fernseher wartet eine Frage' } }; await t.p.locator('.f-addr').fill('192.168.0.21'); await t.tap('.sheet [data-act=test]'); await t.till('a test saves first and says what is wrong', async () => await t.text('.sheet .res') === 'Am Fernseher wartet eine Frage'); t.is('in this order', t.st.calls.slice(-2).map(x => x.do), ['device_save', 'device_test']); t.is('with the address', t.st.calls.at(-2).addr, '192.168.0.21');
    await t.tap('.sheet [data-act=unpair]'); await t.till('unpairing asks', async () => /entkoppeln\?/.test(await t.text('.sheet p'))); await t.tap('.sheet .pill', 1); await t.till('and does it', () => same(t.last(), { do: 'unpair', seat: 'seat1', id: 'c1' })); await t.done();
  },
  async 'names before pictures'(T) {
    const t = await T({ name: 'many' }), { p } = t, row = () => p.evaluate(() => $$('.send .go').map(b => b.textContent || b.getAttribute('aria-label'))), icons = s => p.evaluate(s => $$(s).filter(e => e.offsetWidth || e.getClientRects().length).length, s);
    // What hides a part of its text. A line may stand out a little at the bottom, for letters that go below it.
    const cut = () => p.evaluate(() => document.fonts.ready.then(() => $$('.send span, .to .seg span, .games button > span:not(.pic), .wall button > span:not(.pic), .eat span').filter(e => e.getClientRects().length && (e.scrollWidth > e.clientWidth || e.scrollHeight > e.clientHeight + 4)).map(e => e.textContent)));
    for (const [width, height] of [[412, 835], [360, 760], [814, 898]]) {
      await p.setViewportSize({ width, height }); await t.tap('.mini [data-v=seat1]'); await wait(120); t.is(`the devices of this seat at ${width} × ${height}`, await row(), ['Aufs Shield', 'Surface', 'Tablet']); t.is('nothing is cut', await cut(), []); t.is('and the page needs no scrolling', await p.evaluate(() => { const e = $('.p-start'); return e.scrollHeight <= e.clientHeight; }));
      await t.tap('.mini [data-v=seat2]'); await wait(120); t.is('where there is room, the others wait behind an arrow', await row(), ['Aufs Shield', 'Unbenannt', 'Weitere Geräte']); t.is('nothing is cut there', await cut(), []); await t.tap('.mini [data-v=seat1]');
    }
    await p.setViewportSize({ width: 412, height: 835 }); await t.tap('.tabs button', 1); await wait(120); t.is('the picture can go to the devices of the seat', await p.evaluate(() => $$('.to button').map(b => b.textContent)), ['Shield', 'Surface', 'Tablet']); t.is('all of them readable', await cut(), []); t.is('with their pictures', await icons('.to .ic'), 3);
    const four = t.st.state.devices.map(d => ({ ...d, seats: ['seat1', 'seat2'] })); t.st.set({ devices: four }); await t.till('with four of them', async () => await p.locator('.to button').count() === 4); t.is('the names stay', await cut(), []); t.is('and the pictures go', await icons('.to .ic'), 0);
    await t.tap('.tabs button', 0); await wait(120); t.is('on the board, too', [(await row()).length, await cut(), await icons('.send .main .ic'), await icons('.send .go:not(.main) span')], [4, [], 1, 2]); await t.tap('.send [data-act=more]'); await t.till('and the arrow has all of them', async () => await p.locator('.sheet .ways button').count() === 4);
    await p.keyboard.press('Escape'); await t.tap('.tabs button', 3); await wait(120); t.is('a container has a long name, too', [await p.evaluate(() => $$('.eat span').some(e => e.textContent === 'modell-server-gross-q25')), await cut()], [true, []]); await t.done();
  },
  async 'a warning and everything else'(T) {
    // It can stay for days, so the page has to have room for it: on the closed phone, on the open one, and with three lines under a game.
    const t = await T({ name: 'many' }), { p } = t, room = () => p.evaluate(() => document.fonts.ready.then(() => { const e = $('.p-start'), [a, b, c] = ['.tl', '.bl', '.bm'].map(s => $(s).getBoundingClientRect()); return { over: Math.max(0, e.scrollHeight - e.clientHeight), apart: Math.min(b.top - a.bottom, c.top - b.bottom) >= 8, title: Math.round($('.note b').offsetHeight / parseFloat(getComputedStyle($('.note b')).lineHeight)) }; }));
    t.st.set({ alerts: [{ k: 'disk', lv: 2, t: 'Nur noch 10,3 GB Platz', b: 'Unter 8 GB gehen die Seats sofort aus.' }] }); await t.till('it is there', async () => await p.locator('.note').count() === 1);
    for (const [width, height] of [[412, 880], [412, 835], [814, 860]]) { await p.setViewportSize({ width, height }); await wait(150); t.is(`nothing is pushed out at ${width} × ${height}`, await room(), { over: 0, apart: true, title: 1 }); }
    const tall = await p.locator('.hero').evaluate(e => e.offsetHeight); t.st.set({ alerts: [] }); await t.till('once it is gone, the picture gets the room back', async () => await p.locator('.hero').evaluate(e => e.offsetHeight) > tall + 40); await t.done();
  },
  async 'one device with two names'(T) {
    const t = await T({ name: 'many' }), open = async id => { await t.tap(`.p-geraete [data-id=${id}]`); await t.till('its sheet', () => t.p.evaluate(() => $('.sheet').open && !!$('.f-name'))); }; await t.tap('.tabs button', 2); t.is('one without a name asks for it', await t.text('.p-geraete [data-key=unbenannt] small'), 'Tipp es an und gib ihm einen Namen');
    await open('unbenannt'); t.is('there is nothing to delete first', await t.p.locator('.f-name').inputValue(), ''); await t.p.locator('.f-name').fill('surface '); await t.tap('.sheet [data-act=savedev]'); await t.till('the same name again', async () => await t.text('.sheet p') === 'Surface gibt es schon. Ist das dasselbe Gerät?'); await t.tap('.sheet .pill', 0); await t.till('can be a mistake', async () => await t.text('.toast.bad') === 'Dann braucht es einen anderen Namen'); t.is('and nothing is saved', t.st.calls, []);
    await open('unbenannt'); await t.p.locator('.f-name').fill('surface'); await t.tap('.sheet [data-act=savedev]'); await t.till('or meant', async () => /dasselbe Gerät/.test(await t.text('.sheet p'))); await t.tap('.sheet .pill', 1); await t.till('then it is one', () => same(t.last(), { do: 'device_save', id: 'surface', name: 'Surface', kind: 'laptop', clients: ['Surface', 'roth'], by: 'helper', addr: '', service: '' }));
    await open('surface'); await t.p.locator('.f-name').fill('Tablet'); await t.tap('.sheet [data-act=savedev]'); await t.till('asked again', async () => /^Tablet gibt es schon/.test(await t.text('.sheet p'))); await t.tap('.sheet .pill', 1); await t.till('what is set up stays', () => same(t.last(), { do: 'device_save', id: 'surface', name: 'Tablet', kind: 'laptop', clients: ['Surface', 'TabS9-Ultra'], by: 'helper', addr: '', service: '' })); t.is('nothing else was asked', t.st.calls.length, 2); await t.done();
  },
  async 'words above an open sheet'(T) {
    const t = await T(); await t.tap('.tabs button', 2); await t.tap('.p-geraete [data-id=shield]'); t.st.answers.device_save = { code: 409, body: { error: 'Das ist keine Adresse im Heimnetz' } }; await t.p.locator('.f-addr').fill('8.8.8.8'); await t.tap('.sheet [data-act=savedev]'); await t.till('a refusal is said', async () => await t.text('.toast.bad') === 'Das ist keine Adresse im Heimnetz'); await wait(450); t.is('and the sheet stays', await t.p.evaluate(() => $('.sheet').open));
    // Whether it can be seen, only the picture tells: what lies behind an open sheet has the same text and the same place.
    const r = await t.p.evaluate(() => { const { x, y, width, height } = $('.toast').getBoundingClientRect(); return { x, y, width, height }; }), shot = [...await t.p.screenshot({ clip: r })];
    t.is('where it can be read', await t.p.evaluate(async b => { const i = await createImageBitmap(new Blob([new Uint8Array(b)], { type: 'image/png' })), g = new OffscreenCanvas(i.width, i.height).getContext('2d'); g.drawImage(i, 0, 0); return [...g.getImageData(9, i.height >> 1, 1, 1).data].slice(0, 3); }, shot), [58, 35, 23]); await t.done();
  },
  async 'the last hour'(T) {
    const t = await T(), { p } = t; await t.tap('.tabs button', 3); for (const k of ['temp', 'load', 'ram']) { await t.tap(`[data-act=chart][data-v=${k}]`); await wait(80); t.is(`the numbers of "${k}" stand beside the lines`, await p.evaluate(() => { const r = $('.chart svg').getBoundingClientRect(), a = $$('.chart em').map(e => e.getBoundingClientRect()); return [a.length > 1, a.every(e => e.left >= r.right), a.every(e => e.right <= $('.chart').getBoundingClientRect().right + 1)]; }), [true, true, true]); }
    await t.tap('[data-act=chart][data-v=temp]'); await p.locator('.chart').scrollIntoViewIfNeeded(); const r = await p.locator('.chart svg').boundingBox(), at = async x => { await p.mouse.move(r.x + x, r.y + 40); await wait(60); return p.evaluate(() => [$('.tip').textContent.replace(/.* °C /, ''), Math.round(+$('.chart').style.getPropertyValue('--x') * 100) / 100]); }; t.is('its right end is now', await at(r.width - 1), ['jetzt', 1]); t.is('and its left one an hour ago', await at(1), ['vor 59 min', 0]); await t.done();
  },
  async 'settings and notifications'(T) {
    const t = await T({ init: () => { Object.defineProperty(navigator, 'serviceWorker', { value: { register: async () => ({ pushManager: { getSubscription: async () => null, subscribe: async o => { window.sub = o; return { toJSON: () => ({ endpoint: 'https://fcm.googleapis.com/fcm/send/abc', keys: { p256dh: 'P', auth: 'A' } }) }; } } }), addEventListener() {} } }); } }); await t.tap('.tabs button', 3);
    await t.tap('[data-act=phone]'); await t.till('this phone is signed up', () => t.last()?.do === 'subscribe'); t.is('with its keys', t.last(), { do: 'subscribe', endpoint: 'https://fcm.googleapis.com/fcm/send/abc', p256dh: 'P', auth: 'A' }); t.is('for our key', await t.p.evaluate(() => [sub.userVisibleOnly, sub.applicationServerKey.length]), [true, 65]);
    await t.till('and says so', async () => await t.p.locator('[data-act=phone]').getAttribute('aria-checked') === 'true'); await t.tap('[data-act=pushtest]'); await t.till('a test can be sent', () => same(t.last(), { do: 'push_test' })); await t.tap('[data-act=notify][data-v=ready]'); await t.till('a kind can be switched off', () => t.last().do === 'settings' && t.last().notify.ready === false && t.last().notify.ram === true);
    await t.p.locator('input[type=range]').evaluate(e => { e.value = 9.5; e.dispatchEvent(new Event('change', { bubbles: true })); }); await t.till('the limit can be moved', () => t.last().notify?.ram_gb === 9.5); await t.tap('[data-act=chart][data-v=ram]'); await t.till('the picture changes', async () => /bei 4 GB endet/.test(await t.text('.chart .key')));
    await t.tap('[data-act=sheet][data-v=home]'); await t.p.locator('.f-url').fill('http://192.168.0.10:8123'); await t.p.locator('.f-token').fill('geheim'); await t.tap('.sheet [data-act=savehome]'); await t.till('Home Assistant', () => same(t.last(), { do: 'settings', home_url: 'http://192.168.0.10:8123', home_token: 'geheim' })); await t.tap('[data-act=phone]'); await t.till('and no more messages', () => same(t.last(), { do: 'unsubscribe' })); await t.done();
  },
  async 'back and offline'(T) {
    const t = await T(); await t.tap('.tabs button', 1); await t.tap('.tabs button', 3); await t.p.goBack(); await t.till('back leads to the board', () => t.p.evaluate(() => U.tab === 'start')); t.st.closed = 'weg'; t.st.code = 502; t.st.cut();
    await t.till('a lost connection is said', async () => await t.text('.p-start h1') === 'Keine Verbindung', 7000); t.is('nothing can be pressed', await t.p.locator('.m:not([disabled]), .go:not([disabled])').count(), 0); t.is('and nobody is asked for a code', await t.p.locator('.gate').count(), 0); t.st.closed = null; await t.till('and comes back by itself', async () => await t.text('.p-start h1') === 'Bereit', 9000); await t.done();
  },
  async 'an update'(T) {
    const t = await T(), mark = () => t.p.evaluate(() => { window.old = true; }), isNew = v => t.p.evaluate(v => !window.old && document.documentElement.dataset.version === v, v);
    await mark(); await wait(1200); t.is('nothing happens without one', await t.p.evaluate(() => window.old)); t.st.version = '0.2.0'; t.st.cut(); await t.till('the page renews itself', () => isNew('0.2.0'));
    // As if the phone went on to show the kept page.
    await mark(); t.st.hello = '0.3.0'; t.st.cut(); await t.till('and tries it once more', () => isNew('0.2.0')); await mark(); await wait(2500); t.is('but not for ever', await t.p.evaluate(() => window.old)); await t.done();
  },
  async 'kept for a page without a server'(T) {
    const t = await T({ sw: true }); await t.till('the worker took over', () => t.p.evaluate(async () => { await navigator.serviceWorker.ready; return !!navigator.serviceWorker.controller || (await caches.open('board-1').then(c => c.keys())).length >= 9; }));
    // This browser shows no notifications, so the worker's own calls are looked at.
    const w = t.c.serviceWorkers()[0], note = (data, action) => w.evaluate(async ([d, a]) => {
      const shown = []; Object.defineProperty(self.registration, 'showNotification', { configurable: true, value: async (title, o) => { shown.push({ title, body: o.body, tag: o.tag, actions: (o.actions || []).map(x => x.action), stays: !!o.requireInteraction, data: o.data }); } });
      const send = async e => { let job; Object.defineProperty(e, 'waitUntil', { value: p => { job = p; } }); self.dispatchEvent(e); await job; }; await send(new PushEvent('push', { data: JSON.stringify(d) }));
      if (a) await send(Object.assign(new ExtendableEvent('notificationclick'), { action: a, notification: { close() {}, data: shown[0].data } })); return shown;
    }, [data, action]);
    t.is('a push becomes a notification', await note({ k: 'ram', t: 'Nur noch 4,8 GB RAM frei', b: 'Seat 1 31 GB', u: 'system', a: [] }), [{ title: 'Nur noch 4,8 GB RAM frei', body: 'Seat 1 31 GB', tag: 'ram', actions: [], stays: true, data: { u: 'system' } }]);
    t.st.state.play.until = 1.8e9; const n = await note({ k: 'end', t: 'Die Session endet in 15 Minuten', b: '', u: 'start', a: [['extend60', '1 Stunde länger']] }, 'extend60'); t.is('its button reaches the service', t.last(), { do: 'play_extend', minutes: 60 }); t.is('and the answer is shown', /^Verlängert bis/.test(n[1]?.body));
    await t.p.reload(); await t.till('running under the worker', () => t.p.evaluate(() => !!navigator.serviceWorker.controller)); t.st.close(); await t.p.reload({ waitUntil: 'load' }); await t.till('the page opens without a server', async () => await t.text('.p-start h1') === 'Keine Verbindung', 9000); t.is('with its font', await t.p.evaluate(() => document.fonts.ready.then(() => document.fonts.check('20px Saira')))); await t.done();
  },
  async 'unfolded'(T) {
    const t = await T({ name: 'running', w: 814, h: 898 }); t.is('board and seat side by side', await t.p.evaluate(() => ['.p-start', '.p-seats'].map(s => getComputedStyle($(s)).display))  , ['flex', 'flex']); await t.tap('.tabs [data-v=system]'); await t.till('the right half changes', () => t.p.evaluate(() => getComputedStyle($('.p-system')).display === 'flex' && getComputedStyle($('.p-start')).display === 'flex' && getComputedStyle($('.p-seats')).display === 'none')); await t.tap('.srow button', 0); await t.till('and back', () => t.p.evaluate(() => getComputedStyle($('.p-seats')).display === 'flex')); await t.done();
  },
};

const todo = Object.entries(TESTS).filter(([n]) => !process.argv[2] || n.includes(process.argv[2])), t0 = Date.now();
await Promise.all([0, 1, 2, 3, 4].map(async () => { for (let x; (x = todo.shift());) { let last; try { await x[1](async o => { last = await phone(x[0], o); return last; }); } catch (e) { bad++; console.log(`FAIL ${x[0]}: ${e.message.split('\n').slice(0, 3).join(' | ')}`); await last?.done().catch(() => {}); } } }));
console.log(`${good} checks passed, ${bad} failed, ${((Date.now() - t0) / 1000).toFixed(0)} s`);
process.exit(bad ? 1 : 0);
