// Pictures made of numbers, for tests that need one with something on it.
import { deflateSync } from 'node:zlib';

/* A PNG with these rows, each with a zero before it. palette: its colours; then a point is one byte and no longer three. */
export function picture(w, h, rows, palette) {
  const crc = b => { let c = ~0; for (const x of b) { c ^= x; for (let i = 0; i < 8; i++) c = c >>> 1 ^ (c & 1 ? 0xedb88320 : 0); } return ~c >>> 0; };
  const chunk = (t, d) => { const n = Buffer.alloc(4), e = Buffer.alloc(4), body = Buffer.concat([Buffer.from(t), d]); n.writeUInt32BE(d.length); e.writeUInt32BE(crc(body)); return Buffer.concat([n, body, e]); };
  const head = Buffer.alloc(13); head.writeUInt32BE(w); head.writeUInt32BE(h, 4); head.set([8, palette ? 3 : 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', head), ...(palette ? [chunk('PLTE', Buffer.from(palette))] : []), chunk('IDAT', deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}
/* A picture as Polyseat makes it: a plain tile, or one with something in its upper half. */
export function png(w, h, dot) {
  const row = y => { const b = Buffer.alloc(1 + w * 3); for (let x = 0; x < w; x++) { const on = dot && (x - w / 2) ** 2 + (y - h * 0.3) ** 2 < (w * 0.22) ** 2; b.set(on ? dot : [30, 36, 48], 1 + x * 3); } return b; };
  return picture(w, h, Buffer.concat(Array.from({ length: h }, (_, y) => row(y))));
}
