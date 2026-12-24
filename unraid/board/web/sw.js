'use strict';
/* Keeps the app's own files for the moment the way to the server is gone, and shows the board's notifications. */
const CACHE = 'board-1', SHELL = ['/', '/board.css', '/chip.js', '/app.js', '/fps.js', '/remote.js', '/manifest.webmanifest', '/icon.svg', '/icon-192.png', '/saira.woff2'];

addEventListener('install', e => e.waitUntil(caches.open(CACHE).then(c => c.addAll(SHELL)).then(() => self.skipWaiting())));
addEventListener('activate', e => e.waitUntil((async () => { for (const k of await caches.keys()) if (k !== CACHE && k !== 'pass') await caches.delete(k); await self.clients.claim(); })()));
addEventListener('fetch', e => { const u = new URL(e.request.url); if (e.request.method === 'GET' && u.origin === location.origin && SHELL.includes(u.pathname)) e.respondWith(fresh(e.request, u.pathname)); });

/* The server's file if it comes soon, otherwise the kept one: outside the home network the name leads nowhere, and finding
   that out can take long. */
async function fresh(request, path) {
  const kept = await caches.open(CACHE), net = fetch(request).then(r => { if (r.status === 200) kept.put(path, r.clone()); return r; });
  const r = await Promise.race([net.catch(() => null), new Promise(done => setTimeout(done, 2500))]);
  return r || await kept.match(path) || net;
}

const LOOK = { icon: '/icon-192.png', badge: '/badge.png', lang: 'de' };
addEventListener('push', e => {
  let n = {}; try { n = e.data.json(); } catch { /* still say that something happened */ }
  e.waitUntil(self.registration.showNotification(n.t || 'Polyseat', { ...LOOK, body: n.b || '', tag: n.k || 'board', renotify: true, requireInteraction: ['pair', 'ram', 'disk', 'sleep'].includes(n.k), vibrate: n.k === 'ram' ? [80, 60, 80, 60, 160] : [60, 50, 60], data: { u: n.u }, actions: (n.a || []).map(([action, title]) => ({ action, title })) }));
});

/* The buttons of a notification. Anything not in this list only opens the board. */
const DO = { extend60: { do: 'play_extend', minutes: 60 }, sleep30: { do: 'sleep', minutes: 30 }, sleepoff: { do: 'sleep', minutes: 0 } };
addEventListener('notificationclick', e => { e.notification.close(); e.waitUntil(DO[e.action] ? act(DO[e.action]) : open(e.notification.data?.u)); });
async function act(what) {
  const at = t => new Date(t * 1000).toLocaleTimeString('de-DE', { hour: '2-digit', minute: '2-digit' }); let body;
  try {
    // The page has put its key there.
    const pass = await (await caches.open('pass')).match('/pass').then(r => r?.text()), r = await fetch('/api/do', { method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${pass}` }, body: JSON.stringify(what) }), j = await r.json();
    body = !r.ok ? j.error || 'Das hat nicht geklappt' : j.until ? `Verlängert bis ${at(j.until)}` : j.sleep ? `Sleep-Timer bis ${at(j.sleep)}` : 'Der Sleep-Timer ist aus';
  } catch { body = 'Keine Verbindung zum Server. Bist du im WLAN zu Hause?'; }
  return self.registration.showNotification('Polyseat', { ...LOOK, body, tag: 'done', silent: true });
}
async function open(where) {
  const [page] = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
  if (page) { await page.focus().catch(() => {}); return page.postMessage({ open: where }); }
  return self.clients.openWindow(`/?p=${encodeURIComponent(where || 'start')}`);
}
