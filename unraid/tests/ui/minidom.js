'use strict';
/* Just enough of a browser for the page's own script to run against the page's own markup in node, for test_webui.py. No packages.
 * What psu.js needs is here and nothing else: an unknown selector or a tag that is not closed throws, so that no test passes
 * because something was silently ignored. How the page looks is what harness.py is for. */

const VOID = new Set(['link', 'input', 'br', 'img', 'meta', 'hr']);
const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', middot: '\u00b7', nbsp: '\u00a0' };
const decode = (text) => text.replace(/&(\w+);/g, (all, name) => {
  if (!(name in ENTITIES)) { throw new Error('unknown entity ' + all); }
  return ENTITIES[name];
});

class Text {
  constructor(text) { this.textContent = String(text); this.parentNode = null; }
}

class Element {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.attrs = new Map();
    this.childNodes = [];
    this.parentNode = null;
    this.listeners = {};
    this.style = {};
    this.dataset = new Proxy({}, { get: (_, key) => this.attrs.get('data-' + String(key).replace(/[A-Z]/g, (c) => '-' + c.toLowerCase())) });
    this.classList = { toggle: (name, on) => {
      const rest = this.className.split(/\s+/).filter((c) => c && c !== name);
      this.className = (on ? rest.concat(name) : rest).join(' ');
    } };
  }
  getAttribute(name) { return this.attrs.has(name) ? this.attrs.get(name) : null; }
  setAttribute(name, value) { this.attrs.set(name, String(value)); }
  removeAttribute(name) { this.attrs.delete(name); }
  appendChild(child) { child.parentNode = this; this.childNodes.push(child); return child; }
  remove() { if (this.parentNode) { this.parentNode.childNodes = this.parentNode.childNodes.filter((c) => c !== this); this.parentNode = null; } }
  get children() { return this.childNodes.filter((c) => c instanceof Element); }
  get textContent() { return this.childNodes.map((c) => c.textContent).join(''); }
  set textContent(text) { this.childNodes = []; if (text !== '') { this.appendChild(new Text(text)); } }
  get value() {
    if (this.tagName !== 'SELECT') { return this.attrs.get('value') || ''; }
    const options = this.querySelectorAll('option');
    return (options.filter((o) => o.attrs.has('selected'))[0] || options[0]).attrs.get('value');
  }
  set value(value) {
    if (this.tagName !== 'SELECT') { this.attrs.set('value', String(value)); return; }
    this.querySelectorAll('option').forEach((o) => { if (o.attrs.get('value') === value) { o.setAttribute('selected', ''); } else { o.removeAttribute('selected'); } });
  }
  matches(selector) {
    const m = /^([a-z][a-z0-9]*)?((?:#[\w-]+|\.[\w-]+|\[[\w-]+(?:="[^"]*")?\])*)$/.exec(selector);
    if (!m || selector === '') { throw new Error('selector not supported by minidom: ' + selector); }
    if (m[1] && this.tagName !== m[1].toUpperCase()) { return false; }
    return (m[2].match(/#[\w-]+|\.[\w-]+|\[[^\]]*\]/g) || []).every((part) => {
      if (part[0] === '#') { return this.id === part.slice(1); }
      if (part[0] === '.') { return this.className.split(/\s+/).includes(part.slice(1)); }
      const [, name, value] = /^\[([\w-]+)(?:="([^"]*)")?\]$/.exec(part);
      return this.attrs.has(name) && (value === undefined || this.attrs.get(name) === value);
    });
  }
  closest(selector) { for (let e = this; e; e = e.parentNode) { if (e.matches(selector)) { return e; } } return null; }
  querySelectorAll(selector) { return this.children.flatMap((c) => (c.matches(selector) ? [c] : []).concat(c.querySelectorAll(selector))); }
  querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
  addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
  removeEventListener(type, fn) { this.listeners[type] = (this.listeners[type] || []).filter((f) => f !== fn); }
  dispatchEvent(event) { (this.listeners[event.type] || []).slice().forEach((fn) => fn.call(this, event)); return true; }
  click() { if (!this.disabled) { this.dispatchEvent({ type: 'click', preventDefault() {} }); } }
  focus() {}
  /* a <dialog>: the browser fires "close" later, not from within close() */
  showModal() { if (this.open) { throw new Error('the dialog is open already'); } this.open = true; }
  close() { if (this.open) { this.open = false; Promise.resolve().then(() => this.dispatchEvent({ type: 'close' })); } }
}
/* a hidden or disabled button is one through its attribute, exactly as in the markup */
for (const name of ['hidden', 'disabled', 'open']) {
  Object.defineProperty(Element.prototype, name, { get() { return this.attrs.has(name); }, set(on) { if (on) { this.attrs.set(name, ''); } else { this.attrs.delete(name); } } });
}
for (const [name, attr] of [['className', 'class'], ['id', 'id'], ['href', 'href'], ['src', 'src'], ['title', 'title']]) {
  Object.defineProperty(Element.prototype, name, { get() { return this.attrs.get(attr) || ''; }, set(value) { this.attrs.set(attr, String(value)); } });
}

function parse(html) {
  const root = new Element('body');
  let at = root, end = 0;
  for (const m of html.matchAll(/<!--[\s\S]*?-->|<(\/?)([a-z][a-z0-9]*)((?:\s+[\w-]+(?:="[^"]*")?)*)\s*>|[^<]+/gi)) {
    if (m.index !== end) { throw new Error('markup not understood at: ' + html.slice(end, end + 80)); }
    end = m.index + m[0].length;
    if (m[0].startsWith('<!--')) { continue; }
    if (!m[2]) { at.appendChild(new Text(decode(m[0]))); continue; }
    if (m[1]) {
      if (at.tagName !== m[2].toUpperCase()) { throw new Error(`</${m[2]}> closes <${at.tagName.toLowerCase()}> near: ` + html.slice(end - 80, end)); }
      at = at.parentNode;
      continue;
    }
    const el = at.appendChild(new Element(m[2]));
    for (const a of m[3].matchAll(/([\w-]+)(?:="([^"]*)")?/g)) { el.setAttribute(a[1], decode(a[2] || '')); }
    if (!VOID.has(m[2].toLowerCase())) { at = el; }
  }
  if (end !== html.length || at !== root) { throw new Error('markup ends inside <' + at.tagName.toLowerCase() + '>'); }
  return root;
}

/* Opens a .page file (its PHP taken out). `api(action, fields)` answers every request of the page with an object or a promise of
 * one; fields is null for a read. Returns { body, requests, intervals }: what was asked, and the functions of the page's timers,
 * which run only when a test calls them; a timer that was ended is gone from there. */
exports.openPage = function (source, api) {
  const body = parse(source.split('\n---\n').slice(1).join('\n---\n').replace(/<\?[\s\S]*?\?>/g, ''));
  const requests = [], intervals = [];
  const bus = new Element('window');
  globalThis.document = { body, hidden: false, activeElement: null, createElement: (tag) => new Element(tag), createTextNode: (text) => new Text(text),
    getElementById: (id) => body.querySelector('#' + id), querySelector: (s) => body.querySelector(s),
    addEventListener: (...a) => bus.addEventListener(...a), removeEventListener: (...a) => bus.removeEventListener(...a) };
  globalThis.window = globalThis;
  globalThis.addEventListener = (...a) => bus.addEventListener(...a);
  globalThis.location = { hash: '' };
  globalThis.history = { replaceState() {} };
  globalThis.setInterval = (fn) => { intervals.push(fn); return intervals.length; };
  globalThis.clearInterval = (id) => { delete intervals[id - 1]; };
  globalThis.fetch = (url, options) => {
    const fields = options.method === 'POST' ? Object.fromEntries(options.body) : null;
    const action = fields ? fields.action : new URLSearchParams(url.split('?')[1]).get('action');
    requests.push(fields ? 'POST ' + new URLSearchParams(Object.entries(fields).filter(([k]) => k !== 'psu_csrf')) : action);
    return Promise.resolve(api(action, fields)).then((answer) => ({ json: () => Promise.resolve(JSON.parse(JSON.stringify(answer))) }));
  };
  return { body, requests, intervals };
};
