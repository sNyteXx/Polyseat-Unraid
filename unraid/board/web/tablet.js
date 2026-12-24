'use strict';
/*
 * The page an Android device gets its helper from. Whoever opens it needs no key: the code that comes with the address, or
 * that somebody types, is what the helper gets one of its own for.
 */
const box = document.querySelector('input'), go = document.querySelector('.with .pill'), say = document.querySelector('.err');
const plain = t => t.toUpperCase().replace(/[^A-Z0-9]/g, '');

/* The link opens the helper and hands it the code. Where there is no helper yet, the browser comes back here instead. */
function show() {
  const code = plain(box.value), here = location.origin;
  if (code.length !== 8) { go.removeAttribute('href'); go.setAttribute('aria-disabled', 'true'); return; }
  go.removeAttribute('aria-disabled');
  go.href = `intent://join?board=${encodeURIComponent(here)}&code=${code}#Intent;scheme=polyseat;package=polyseat.helper;S.browser_fallback_url=${encodeURIComponent(`${here}/tablet?ohne#${code}`)};end`;
}

function arrive() {
  const code = plain(location.hash);
  if (code.length === 8) box.value = `${code.slice(0, 4)}-${code.slice(4)}`;
  say.textContent = location.search === '?ohne' ? 'Die App ist noch nicht auf diesem Gerät. Lad sie zuerst, und tipp dann noch einmal hier.' : '';
  show();
}
box.addEventListener('input', () => { say.textContent = ''; show(); });
box.addEventListener('keydown', e => { if (e.key === 'Enter') { box.blur(); if (go.href) go.click(); } });
go.addEventListener('click', e => { if (!go.href) { e.preventDefault(); say.textContent = 'Der Code hat acht Zeichen.'; box.focus(); } });
addEventListener('hashchange', arrive);
arrive();
