'use strict';
/* How a game runs: every picture while it is drawn, a report when it is over, and what can be done to make it run better.
   The service reads along what MangoHud writes down in the seat, and nothing of that is to be seen in the game. Loaded
   between app.js and remote.js. */

// ------------------------------------------------------------------ the running line
const Track = {
  /* For each picture how long it took, when it was over, and whether it came late. In milliseconds since the line began. */
  ms: [], to: [], late: [], end: 0, head: 0, pace: 1, seat: '', since: 0, k: null, fed: 0, cap: 0, raf: 0, at: 0, css: null,
  /* Called with everything the service says about frames, because it says each picture only once. */
  feed() {
    const s = seat(), f = framesOf(s); if (!f) return;
    // Nobody has looked for a while: what was there before does not belong to what comes now.
    if (s.n !== this.seat || f.since !== this.since || performance.now() - this.fed > 5000) Object.assign(this, { ms: [], to: [], late: [], end: 0, head: 0, pace: 1, seat: s.n, since: f.since, k: null });
    this.cap = f.cap || 120; if (f.k === this.k || !f.t.length) return; this.k = f.k; this.fed = performance.now(); this.css = null;
    f.t.forEach((t, i) => { this.end += t / 10; this.ms.push(t / 10); this.to.push(this.end); this.late.push(f.x.includes(i)); });
    const old = this.to.findIndex(t => t > this.end - 16000); if (old > 0) for (const l of [this.ms, this.to, this.late]) l.splice(0, old);
    // A second's worth comes at once. The line stays a little behind it, and makes up for a delay so slowly that nobody sees it.
    const off = this.end - 1200 - this.head; this.pace = 1 + clamp(off / 4000, -0.25, 0.4); if (Math.abs(off) > 2500) this.head = Math.max(0, this.end - 1200);
  },
  /* Where it is to be seen just now. */
  place() { return document.hidden ? null : cockpit.open ? $('canvas', cockpit) : page() === 'seats' && view() === 'fps' ? $('.fps canvas') : null; },
  run() {
    if (this.raf || !this.place()) return;
    this.raf = requestAnimationFrame(t => {
      this.raf = 0; const c = this.place(); if (!c) return;
      const by = clamp(t - this.at, 0, 100) * this.pace; this.at = t; this.head = calm.matches ? this.end : Math.min(this.end, this.head + by); this.draw(c); if (this.head < this.end) this.run();
    });
  },
  /* Low is good: the longer a picture takes, the higher the line goes. */
  draw(c) {
    const W = c.clientWidth, H = c.clientHeight, r = Math.min(3, devicePixelRatio), g = c.getContext('2d'); if (!W || !g) return;
    if (c.width !== Math.round(W * r) || c.height !== Math.round(H * r)) { c.width = Math.round(W * r); c.height = Math.round(H * r); }
    const css = this.css ??= (s => k => s.getPropertyValue(k).trim())(getComputedStyle(c)), side = 34, span = W > 600 ? 12000 : 7000, top = Math.max(4000 / this.cap, 40), y = ms => H - 1 - Math.min(ms, top) / top * (H - 21), x = t => W - side - (this.head - t) / span * (W - side);
    g.setTransform(r, 0, 0, r, 0, 0); g.clearRect(0, 0, W, H); g.font = '12.5px Saira, sans-serif'; g.textBaseline = 'middle'; g.lineJoin = 'round'; g.lineWidth = 1; g.strokeStyle = css('--line'); g.fillStyle = css('--dim'); g.textAlign = 'left';
    for (const f of [this.cap, this.cap / 2, this.cap / 4]) { const at = Math.round(y(1000 / f)) + 0.5; g.beginPath(); g.moveTo(0, at); g.lineTo(W - side, at); g.stroke(); g.fillText(Math.round(f), W - side + 8, at); }
    const from = this.to.findIndex(t => t >= this.head - span), line = new Path2D(); let i = from, a = 0, b = 0; if (from < 0) return;
    for (; i < this.to.length && this.to[i] <= this.head; i++) { a = x(this.to[i]); b = y(this.ms[i]); line.lineTo(a, b); }
    if (i === from) return;
    const under = new Path2D(line), fade = g.createLinearGradient(0, y(2000 / this.cap), 0, H); under.lineTo(a, H); under.lineTo(x(this.to[from]), H); under.closePath(); fade.addColorStop(0, css('--own')); fade.addColorStop(1, 'transparent');
    g.globalAlpha = 0.38; g.fillStyle = fade; g.fill(under); g.globalAlpha = 1; g.strokeStyle = css('--own'); g.lineWidth = 1.6; g.stroke(line);
    const dot = (px, py, size, color) => { g.beginPath(); g.arc(px, py, size, 0, 7); g.fillStyle = color; g.fill(); }; dot(a, b, 3.5, css('--ink'));
    g.textAlign = 'center'; let had = -99; for (let k = from; k < i; k++) if (this.late[k]) { const px = x(this.to[k]), py = y(this.ms[k]); dot(px, py, 3, css('--bad')); if (px - had > 52) { g.fillText(`${Math.round(this.ms[k])} ms`, clamp(px, 22, W - side - 18), py - 11); had = px; } }
  },
};

// ------------------------------------------------------------------ while somebody plays
const framesOf = s => S.fps?.[s?.n];
/* The frame rate to show beside a game. 0: there is none. */
const rate = s => { const f = framesOf(s); return f && !f.why ? Math.round(f.fps) : 0; };
const when = t => { const day = x => new Date(x * 1000).setHours(0, 0, 0, 0), ago = Math.round((day(now()) - day(t)) / 864e5); return ago < 1 ? `heute ${clock(t)}` : ago < 2 ? `gestern ${clock(t)}` : `am ${date(t)}`; };
const testing = (f, no) => h`<div class="test"><span><b>${f.test.wait > 0 ? `Beginnt in ${f.test.wait}\u00a0s` : `Misst noch ${f.test.left}\u00a0s`}</b><small>${f.test.wait > 0 ? 'Geh dorthin, wo du messen willst' : 'Spiel einfach weiter'}</small></span>${no && h`<button class="pill quiet" data-act="unmeasure">Abbrechen</button>`}<i style="--w:${f.test.wait > 0 ? 0 : clamp(1 - f.test.left / 60)}"></i></div>`;
const NUMBERS = f => [['Schnitt', de(f.avg), 'FPS'], ['1\u00a0% Low', de(f.low), 'FPS'], ['Ruckler', f.hits]];
const canvas = () => h`<canvas data-keep data-key="line" role="img" aria-label="Wie lange jedes Bild der letzten Sekunden gebraucht hat"></canvas>`;
function liveView(s, f) {
  const g = S.gpu || {}, card = S.play?.gpu !== 'intel' && g.ok && [`${g.temp}\u00a0°C`, `${g.watt}\u00a0W`, `${de(g.vram, 1)}\u00a0GB VRAM`].join(', ');
  return h`<div class="now" data-key="now"><p><b>${f.fps > 0 ? Math.round(f.fps) : '–'}</b><i>FPS</i></p><dl>${NUMBERS(f).map(([t, v]) => h`<div><dt>${t}</dt><dd>${v}</dd></div>`)}</dl></div>${canvas()}
    <p class="note2" data-key="about">${f.n} seit ${dur(now() - (s.game?.since || f.since))}${card && `, GPU ${card}`}. Eine Zacke nach oben ist ein Ruckler.</p>
    ${f.test ? testing(f, true) : h`<div class="btns" data-key="do"><button class="pill" data-act="measure">60 Sekunden messen</button><button class="pill quiet" data-act="cockpit">Cockpit</button></div>`}
    ${limits(f.n, f, 'schwankt')}${company(f)}`;
}
/* The limits that suit the device, the owner's one, and which one the service would take. */
function limits(n, { rate, steps, fit }, sways) {
  if (!steps?.length) return ''; const own = S.set?.limits?.find(l => l.n === n)?.fps, is = own < rate ? steps.find(x => x <= own) ?? steps.at(-1) : 0;
  return h`<div class="limit" data-key="limit"><h2>FPS-Grenze <span class="mini" role="group" aria-label="FPS-Grenze">${[0, ...steps].map(x => h`<button data-act="limit" data-n="${n}" data-v="${x}" aria-pressed="${x === is}"${x > 0 && x === fit && h` class="hint"`}>${x || 'Ohne'}</button>`)}</span></h2>${fit && fit !== is && h`<p class="note2">Das Spiel ${sways} stark. Eine Grenze von ${fit}&nbsp;FPS könnte es ruhig halten.</p>`}</div>`;
}
const hushed = n => S.set?.quiet?.some(q => q.n === n), kerne = n => n === 1 ? 'einen Kern' : `${n}\u00a0Kerne`;
/* Who else computes at the moment, and who has to make do with less for it. */
function company(f) {
  const [n, cores, can] = f.by || [], less = n && hushed(n), held = (S.calm?.held || []).filter(x => x !== n);
  return [n && h`<div class="card" data-key="by"><span><b>${high(n)} rechnet nebenbei</b><small>mit ${de(cores, 1)}&nbsp;Kernen${less && ', schon gebremst'}</small></span>${can && !less && h`<button class="pill quiet" data-act="hush" data-v="${n}">Bremsen</button>`}</div>`, held.length > 0 && h`<p class="note2" data-key="held">Gebremst, solange du spielst: ${both(held)}.</p>`];
}
function quietView(s, f) {
  const why = f?.why || 'idle';
  if (why === 'off') return h`<div class="why" data-key="why"><b>FPS messen ist aus</b><small>Eingeschaltet schreibt der Seat mit, wie lange jedes Bild braucht. Im Spiel siehst du davon nichts.</small><button class="pill" data-act="fps">Einschalten</button></div>`;
  if (why === 'own') return h`<div class="why" data-key="why"><b>Hier misst schon jemand anders</b><small>MangoHud ist auf ${s.label} von Hand eingestellt, und das Board lässt es so.</small></div>`;
  if (why === 'wait') return h`<div class="why" data-key="why"><b>Noch kein Spiel zu sehen</b><small>Sobald eins läuft, steht hier jedes einzelne Bild.</small></div>`;
  return h`<div class="why" data-key="why"><b>${on(s) ? 'Gerade schaut niemand zu' : `${s.label} ist aus`}</b><small>Sobald du ein Spiel auf einem Gerät spielst, siehst du hier live, wie flüssig es läuft. Danach steht hier eine Auswertung.</small></div>`;
}

// ------------------------------------------------------------------ what is left of it
const plays = () => S.plays || [], report = id => plays().find(p => p.id === id);
/* The cover of the entry it was played from. With another cover an entry has another number, so its name counts, too. */
function face(p) { const s = seats().find(x => x.n === p.seat) || { n: p.seat }; return cover(s, entry(s, p.g) || shelf(s).find(g => g.n === p.n) || { n: p.n, art: '' }); }
const lasted = p => p.test ? `${p.s}\u00a0s` : dur(p.s);
const SOME = 6;
function reportRow(p) {
  const marked = U.marks?.includes(p.id);
  return h`<li data-key="p${p.id}"><button data-act="${U.marks ? 'mark' : 'play'}" data-v="${p.id}"${U.marks && h` aria-pressed="${marked}"`}>${U.marks && h`<s>${marked && ic('check', 16)}</s>`}${face(p)}<span><b>${p.n}</b><small>${p.test ? 'Messung ' : ''}${when(p.end)}, ${lasted(p)}</small></span><em>${de(p.avg)}<small>FPS</small></em></button></li>`;
}
function fpsView(s) {
  if (U.marks) U.marks = U.marks.filter(report);
  const f = framesOf(s), all = plays(), list = U.marks || U.every ? all : all.slice(0, SOME), n = U.marks?.length;
  part('fps', h`${f && !f.why ? liveView(s, f) : quietView(s, f)}
    ${all.length > 0 && h`<h2 data-key="h">Auswertungen${all.length > 1 && !U.marks && h`<span class="mini"><button data-act="compare">Vergleichen</button></span>`}</h2>
    ${U.marks && h`<div class="btns" data-key="cmp"><button class="pill quiet" data-act="compare">Abbrechen</button><button class="pill" data-act="beside"${n < 2 && h` disabled`}>${n < 2 ? 'Wähle mindestens zwei' : `${n} vergleichen`}</button></div>`}
    <ul class="list plays" data-key="list">${list.map(reportRow)}</ul>${list.length < all.length && h`<button class="pill quiet" data-key="every" data-act="every">Alle ${all.length} zeigen</button>`}`}`);
}

/* The frame rate over the whole time, the slowest picture of each moment, and where there are pictures of it. */
const minute = s => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
const nice = v => [30, 60, 90, 120, 150, 180, 240, 360, 480, 600].find(x => x >= v) || Math.ceil(v / 100) * 100;
function curve(p) {
  const { avg, low, s } = p.line, at = x => (clamp(x.at / (s * avg.length)) * 372).toFixed(1), W = 372, H = 104, hi = nice(Math.max(...avg)), n = avg.length, y = v => (H - Math.min(v, hi) / hi * H).toFixed(1), path = (l, c) => h`<path class="${c}" d="${l.map((v, i) => `${i ? 'L' : 'M'}${(i / Math.max(1, n - 1) * W).toFixed(1)} ${y(v)}`).join('')}${n < 2 ? 'h1' : ''}"/>`;
  return h`<div class="chart" data-curve="${p.id}" data-key="curve"><svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="none" role="img" aria-label="FPS über die Zeit, im Schnitt ${de(p.avg)}">${[0, hi / 2, hi].map(m => h`<path class="g" d="M0 ${y(m)}H${W}"/>`)}${path(low, 'b')}${path(avg, 'a')}${p.shots.length > 0 && h`<path class="m" d="${p.shots.map(x => `M${at(x)} ${H}v-7`).join('')}"/>`}${p.shots[p.big] && h`<path class="m" d="M${at(p.shots[p.big])} 0V${H}"/>`}</svg>${[hi / 2, hi].map(m => h`<em style="top:${y(m)}px">${de(m)} FPS</em>`)}<span class="tip" data-keep></span>
    <div class="key"><span style="--c:var(--own)">Schnitt</span><span style="--c:var(--ivory)">langsamstes Bild</span></div></div>`;
}
document.addEventListener('pointermove', e => {
  const c = e.target.closest?.('[data-curve]'); $$('[data-curve].on').forEach(x => x !== c && x.classList.remove('on')); const l = c && U.sheet?.line; if (!l) return;
  const r = $('svg', c).getBoundingClientRect(), n = l.avg.length, i = Math.round(clamp((e.clientX - r.left) / r.width) * (n - 1)), at = i * l.s; c.style.setProperty('--x', i / Math.max(1, n - 1)); c.classList.add('on');
  $('.tip', c).textContent = `${l.avg[i]} FPS, kurz ${l.low[i]}, nach ${minute(at)}`;
});
document.addEventListener('pointerup', () => setTimeout(() => $$('[data-curve].on').forEach(x => x.classList.remove('on')), 1500));

/* Moments in which it stuttered. The service has a picture of some of them, taken a moment later. */
function film(x) {
  const all = x.shots, big = all?.[x.big]; if (!all?.length) return '';
  return h`<h2 data-key="film">Hier hat es geruckelt</h2>${big && h`<figure data-key="big"><img src="${big.url}" alt="Das Spiel nach ${minute(big.at)}"><figcaption>Nach ${minute(big.at)} hing es ${big.ms}&nbsp;ms${big.by && `, nebenbei rechnete ${big.by}`}.</figcaption></figure>`}
    <div class="film" data-key="strip">${all.map((s, i) => h`<button data-act="frame" data-v="${i}" aria-pressed="${x.big === i}" aria-label="Nach ${minute(s.at)}, ${s.ms} Millisekunden"><img src="${s.url}" alt=""><small>${minute(s.at)}<b>${s.ms}&nbsp;ms</b></small></button>`)}</div>`;
}
/* What can be done about whoever has worked meanwhile. */
function remedy(w, can) {
  if (!['who', 'cpu'].includes(w?.k)) return ''; const cores = w.n === 'der Dev-Container' ? 4 : 1, server = w.n === 'der Server selbst';
  return [can && (hushed(w.n) ? h`<small>Er wird ab jetzt gebremst, solange du spielst.</small><button class="pill quiet" data-act="free" data-v="${w.n}">Nicht mehr bremsen</button>` : h`<button class="pill" data-act="hush" data-v="${w.n}">Beim Spielen bremsen</button><small>Dann bekommt er höchstens ${kerne(cores)}, solange du spielst.</small>`),
    server && h`<small>Das können Backups sein oder eine Prüfung der Platten.</small>`, !S.set?.first && (server || w.k === 'cpu') && h`<button class="pill" data-act="first">Spielen Vorfahrt geben</button>`];
}
/* What stood out whenever a game stuttered. It says what was to be seen and no more: whoever worked then need not be to blame. */
function because(p, can) {
  const w = p.why, [t, more] = !w ? [] : { who: [`während ${w.n} rechnete`, `Das waren zusammen ${dur(w.s)} mit rund ${de(w.cores, 1)}\u00a0Kernen.`], own: ['während das Spiel selbst viel rechnete', 'Meist lädt es dann oder baut Shader. Beim nächsten Mal ruckelt es dort oft weniger.'], vram: ['während der Grafikspeicher voll war', 'Kleinere Texturen helfen dann am meisten.'], cpu: ['während der Prozessor voll war', `Am meisten rechnete ${w.n}, im Schnitt mit ${de(w.cores, 1)}\u00a0Kernen.`] }[w.k] || ['', 'Nichts anderes hat auffällig oft gerechnet, wenn es geruckelt hat.'], most = w?.k === 'cpu' && w.s * 2 >= p.s;
  return w && h`<div class="cause" data-key="cause"><b>${!t ? 'Am Server war nichts auffällig' : most ? 'Der Prozessor war die meiste Zeit voll' : w.hits >= p.hits ? `Alle ${p.hits} Ruckler kamen, ${t}` : `${w.hits} von ${p.hits} Rucklern kamen, ${t}`}</b><small>${more}</small>${remedy(w, can)}</div>`;
}
SHEETS.play = x => {
  const p = report(x.id); if (!p) return h`<p>Diese Auswertung gibt es nicht mehr.</p>`;
  const tile = (v, unit, t) => h`<div><dd>${v}${unit && h`<i>${unit}</i>`}</dd><dt>${t}</dt></div>`, row = (t, v, unit, n = 0) => v && h`<li><span>${t}</span><b>${de(v[0], n)}&nbsp;${unit}</b><small>höchstens ${de(v[1], n)}</small></li>`;
  const how = [p.w && size(p.w, p.h), p.cap && (p.cap < p.rate ? `mit deiner Grenze von ${p.cap}\u00a0FPS` : `höchstens ${p.cap}\u00a0FPS`)].filter(Boolean).join(p.mixed ? ' und ' : ', '), about = [p.dev.length && `${p.test ? 'Messung ' : ''}am ${both(p.dev)}`, how && `${p.mixed ? 'meist ' : ''}${how}`].filter(Boolean).join(', '), more = [row('GPU-Temperatur', p.temp, '°C'), row('GPU-Leistung', p.watt, 'W'), row('GPU-Last', p.load, '%'), row('VRAM', p.vram, 'GB', 1), row('CPU des Seats', p.cores, 'Kerne', 1)].filter(Boolean);
  return h`<div class="top">${face(p)}<div><h1>${p.n}</h1><p class="sub">${high(when(p.end))}, ${lasted(p)}</p></div></div>
    <dl class="tiles">${tile(de(p.avg), 'FPS', 'im Schnitt')}${tile(de(p.low), 'FPS', '1\u00a0% Low')}${tile(de(p.low1), 'FPS', '0,1\u00a0% Low')}${tile(de(p.hits), '', 'Ruckler')}${tile(p.worst, 'ms', 'längstes Bild')}${p.s < 600 ? tile(p.s < 90 ? p.s : Math.round(p.s / 60), p.s < 90 ? 's' : 'min', p.test ? 'gemessen' : 'gespielt') : tile(de(p.hits / p.s * 600, 1), '', 'Ruckler je 10 min')}</dl>
    ${x.line ? curve({ ...p, ...x }) : h`<div class="chart" data-key="curve" style="height:131px"></div>`}
    ${film(x)}${because(p, x.can)}${limits(p.n, { ...p, steps: x.steps }, 'schwankte')}${more.length > 0 && h`<ul class="facts" data-key="facts">${more}</ul>`}<p class="note2">${about && `${high(about)}. `}1&nbsp;% Low heißt: 99 von 100 Bildern waren mindestens so schnell.</p>
    <div class="btns"><button class="pill quiet" data-act="forget" data-v="${p.id}">Löschen</button>${plays().length > 1 && h`<button class="pill" data-act="against" data-v="${p.id}">Vergleichen</button>`}</div>`;
};

/* Says who is ahead, but only if it is by more than two rounds of the same game differ anyway. */
function verdict(list) {
  const [a, b] = [...list].sort((x, y) => y.low - x.low), fast = [...list].sort((x, y) => y.avg - x.avg)[0], name = p => list.filter(x => x.n === p.n).length > 1 ? `${p.n} (${when(p.end)})` : p.n;
  if (a.low < b.low * 1.05) return 'Die besten beiden laufen praktisch gleich ruhig.';
  return a === fast || fast.avg < a.avg * 1.03 ? `${name(a)} läuft am ruhigsten${a === fast ? ' und am schnellsten' : ''}.` : `${name(a)} läuft am ruhigsten, ${name(fast)} hat im Schnitt mehr FPS.`;
}
SHEETS.compare = x => {
  const list = x.ids.map(report).filter(Boolean).sort((a, b) => b.avg - a.avg); if (list.length < 2) return h`<p>Dafür braucht es zwei Auswertungen.</p>`;
  const most = Math.max(...list.map(p => p.avg)), sizes = [...new Set(list.map(p => size(p.w, p.h)))], caps = [...new Set(list.map(p => p.cap))], full = list.filter(p => p.cap && p.avg > p.cap * 0.97);
  const but = [sizes.length > 1 && `Die Auflösung war nicht überall gleich: ${both(sizes)}.`, caps.length > 1 && `Die Grenze auch nicht: ${both(caps.map(c => c ? `${c}\u00a0FPS` : 'keine'))}.`, full.length > 0 && `${both([...new Set(full.map(p => p.n))])} läuft an der Grenze${full.every(p => p.cap >= p.rate) ? ' des Bildschirms' : ''}. Ohne sie wäre vielleicht noch mehr drin.`].filter(Boolean);
  return h`<h1>Vergleich</h1><p class="sub">${verdict(list)}</p><div class="key"><span style="--c:var(--pale)">Schnitt</span><span style="--c:var(--own)">1&nbsp;% Low</span></div>
    <ul class="beside">${list.map(p => h`<li><p><b>${p.n}</b><small>${when(p.end)}</small></p><div style="--a:${(p.avg / most).toFixed(3)};--l:${(p.low / most).toFixed(3)}"><i><u>${de(p.low)}</u></i><b>${de(p.avg)}</b></div><small>${p.hits ? `${p.hits} Ruckler in ${lasted(p)}, längstes Bild ${p.worst}\u00a0ms` : `Kein Ruckler in ${lasted(p)}`}${p.watt && `, GPU ${de(p.watt[0])}\u00a0W`}</small></li>`)}</ul>${but.length > 0 && h`<p class="note2">${but.join(' ')}</p>`}`;
};

// ------------------------------------------------------------------ cockpit: the phone stands beside the screen
const cockpit = $('.cock'); let glow = null;
function cockpitView() {
  const s = seat(), f = framesOf(s), g = S.gpu || {}, c = S.cpu || {}, live = f && !f.why, card = S.play?.gpu !== 'intel' && g.ok;
  const facts = [...live ? NUMBERS(f) : [], ...card ? [['GPU', g.temp, '°C'], ['Leistung', g.watt, 'W'], ['VRAM', de(g.vram, 1), 'GB']] : [], ...c.temp != null ? [['CPU', c.temp, '°C']] : [], ...S.cpu ? [['CPU-Last', c.load, '%']] : [], ...S.mem ? [['RAM frei', de(S.mem.free, 1), 'GB']] : []];
  part('cock', h`<header><p><b>${live ? f.n : s ? s.label : 'Polyseat'}</b><small>${live ? `seit ${dur(now() - (s.game?.since || f.since))}` : U.link === 'on' ? 'Gerade läuft hier kein Spiel' : 'Keine Verbindung'}</small></p>${live && !f.test && h`<button class="pill quiet" data-act="measure">60 s messen</button>`}<button data-act="uncockpit" aria-label="Cockpit schließen">${ic('close', 26)}</button></header>
    <p class="rate"><b>${live && f.fps > 0 ? Math.round(f.fps) : '–'}</b><i>FPS</i></p>${canvas()}<dl>${facts.map(([t, v, u]) => h`<div><dd>${v}${u && h`<i>${u}</i>`}</dd><dt>${t}</dt></div>`)}</dl>${live && f.test && testing(f)}`);
}
async function light(stay) { try { if (stay) glow = await navigator.wakeLock?.request('screen'); else { await glow?.release(); glow = null; } } catch { /* the battery says no */ } }
cockpit.addEventListener('close', () => { light(false); if (document.fullscreenElement) document.exitFullscreen().catch(() => {}); paint(); });
// One step back leaves both.
document.addEventListener('fullscreenchange', () => { if (!document.fullscreenElement && cockpit.open) cockpit.close(); });
document.addEventListener('visibilitychange', () => { if (!document.hidden && cockpit.open) light(true); });

// ------------------------------------------------------------------ the last game again
/* What was played last, if it can be brought back: the game, its seat and the device it goes to. */
function lastOne(to) { const l = S.last, s = l && seats().find(x => x.n === l.seat), d = l && (dev(to) || dev(l.dev)); return s && d ? { l, s, d, g: entry(s, l.app) || { n: l.n, art: '' } } : null; }
function lastTile() {
  const x = lastOne(); if (!x) return '';
  return h`<button class="cont" data-key="cont" data-act="resume"${(busy() || U.link !== 'on') && h` disabled`}>${cover(x.s, x.g)}${cover(x.s, x.g)}<span><b>Weiter mit ${x.g.n}</b><small>${onto(x.d)}, zuletzt ${when(x.l.at)}</small></span>${ic('play', 26)}</button>`;
}
/* The shortcut of the app's icon starts it by itself. Whoever has hit it by accident has three seconds. */
const HASTE = 3000;
SHEETS.resume = x => {
  const y = lastOne(x.dev); if (!y) return h`<p>Das geht gerade nicht.</p>`; const more = near(y.s, 4).filter(d => d !== y.d).slice(0, 3);
  return h`<div class="top">${cover(y.s, y.g)}<div><h1>${y.g.n}</h1><p class="sub">Geht gleich weiter</p></div></div><button class="go main fuse" data-act="resume" data-dev="${y.d.id}"><i></i>${ic(y.d.kind, 20)}<span>${onto(y.d)}</span></button>
    ${more.length > 0 && h`<h2>Oder woanders</h2><div class="send">${more.map(d => h`<button class="go" data-act="resume" data-dev="${d.id}">${ic(d.kind, 20)}<span>${d.n}</span></button>`)}</div>`}<button class="pill quiet" data-act="nope">Abbrechen</button>`;
};
/* Where a shortcut or a notification leads, as soon as the service has said what there is. */
function follow() {
  const x = U.later; if (!x || U.link !== 'on' || !S.play || Date.now() > x.until) return;
  if (x.p === 'plays') { if (!S.plays) return; U.later = null; const p = plays()[0]; if (p && now() - p.end < 86400) ACTS.play({ v: p.id }); return; }
  if (S.last === undefined) return; U.later = null; const y = lastOne(x.d); if (!y) return toast('Das Board hat noch nicht gesehen, was du spielst', true); if (busy()) return;
  if (on(y.s) && y.s.streams.includes(y.d.id) && (y.s.game?.g ?? y.s.app?.id) === y.l.app) return toast(`${y.g.n} läuft schon am ${y.d.n}`);
  open('resume', { dev: y.d.id }); const mine = U.sheet; setTimeout(() => { if (U.sheet === mine && !document.hidden) ACTS.resume({ dev: y.d.id }); }, HASTE);
}
document.addEventListener('visibilitychange', () => { if (document.hidden && U.sheet?.k === 'resume') shut(); });

// ------------------------------------------------------------------ actions
/* The phone that has asked for a measurement shows what came out. */
function measured() {
  const a = U.asked; if (!a || !S.plays) return; const p = plays().find(x => x.test && x.seat === a.seat && x.id > a.at), f = S.fps?.[a.seat];
  if (p) { U.asked = null; buzz([20, 60, 30]); if (!U.sheet) ACTS.play({ v: p.id }); } else if (f?.test) a.seen = Date.now(); else if (a.seen && Date.now() - a.seen > 2500) { U.asked = null; toast('Da gab es nichts zu messen', true); }
}
Object.assign(ACTS, {
  fps: async () => { const to = !S.set?.fps; if (await api('settings', { fps: to })) toast(to ? 'FPS werden gemessen' : 'FPS werden nicht mehr gemessen'); },
  first: async () => { const to = !S.set?.first; if (await api('settings', { first: to })) toast(to ? 'Spiele haben Vorfahrt' : 'Spiele haben keine Vorfahrt mehr'); },
  shots: async () => { const to = !S.set?.shots; if (await api('settings', { shots: to })) toast(to ? 'Ruckler werden fotografiert' : 'Es gibt keine Bilder mehr von Rucklern'); },
  hush: d => said('quiet', { who: d.v, on: true }, `${high(d.v)} wird gebremst, solange du spielst`), free: d => said('quiet', { who: d.v, on: false }, `${high(d.v)} wird nicht mehr gebremst`),
  limit: d => said('limit', { game: d.n, fps: +d.v }, +d.v ? `${d.n}: höchstens ${d.v}\u00a0FPS` : `${d.n} hat keine Grenze mehr`), frame: d => { const x = U.sheet; x.big = x.big === +d.v ? null : +d.v; },
  live: d => { keep.seat = d.v; U.view = 'fps'; save(); tab('seats'); }, every: () => { U.every = true; },
  measure: async () => { const { n } = seat(), at = now(); if (await api('measure', { seat: n, seconds: 60 })) { U.asked = { seat: n, at }; buzz(15); } }, unmeasure: () => { U.asked = null; api('measure', { seat: seat().n, seconds: 0 }); },
  cockpit: () => { cockpitView(); cockpit.showModal(); cockpit.focus(); light(true); document.documentElement.requestFullscreen?.({ navigationUI: 'hide' }).catch(() => {}); }, uncockpit: () => cockpit.close(),
  play: async d => { open('play', { id: +d.v }); const x = U.sheet, r = await call(`/api/play?id=${x.id}`).then(q => q.ok ? q.json() : null, () => null); if (!r?.line?.avg?.length || U.sheet !== x) return;
    const { line, steps, can } = r, shots = (r.shots || []).map(({ jpeg, ...s }) => ({ ...s, url: URL.createObjectURL(new Blob([bytes(jpeg)], { type: 'image/jpeg' })) })); Object.assign(x, { line, steps, can, shots }); paint();
  },
  forget: async d => { const p = report(+d.v); if (p && await ask(`Die Auswertung von ${p.n} (${when(p.end)}) löschen?`, 'Löschen')) said('play_forget', { id: p.id }, 'Gelöscht'); },
  // Whoever has just measured several wants to see those.
  compare: () => { const fresh = plays().filter(p => p.test && now() - p.end < 3 * 3600).slice(0, 6); U.marks = U.marks ? null : fresh.length > 1 ? fresh.map(p => p.id) : []; }, against: d => { shut(); U.marks = [+d.v]; U.view = 'fps'; tab('seats'); },
  mark: d => { const id = +d.v; U.marks = U.marks.includes(id) ? U.marks.filter(x => x !== id) : [...U.marks, id].slice(-6); buzz(8); }, beside: () => { open('compare', { ids: U.marks }); },
  resume: async d => {
    const y = lastOne(d.dev); if (!y) return; const { l, s } = y, to = y.d.id, thought = U.sheet?.k === 'resume'; buzz([20, 40, 60]); shut(); keep.seat = s.n; keep.dev[s.n] = to; used(s.n, l.app);
    const r = await api('resume', { ...(to !== l.dev && { device: to }), ...(!thought && think()) }); if (r) U.sent = { job: r.job, args: { device: to, seat: s.n, app: l.app } };
  }, nope: () => shut(),
});
