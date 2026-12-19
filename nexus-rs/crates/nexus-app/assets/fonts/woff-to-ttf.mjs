// WOFF1 -> sfnt (TTF): inflate each table, keep every byte of table data as it is.
import fs from 'node:fs';
import zlib from 'node:zlib';
const [,, inp, out] = process.argv;
const b = fs.readFileSync(inp);
if (b.toString('latin1', 0, 4) !== 'wOFF') throw new Error('not WOFF1');
const flavor = b.readUInt32BE(4), n = b.readUInt16BE(12);
const tables = [];
for (let i = 0; i < n; i++) {
  const o = 44 + i * 20;
  const tag = b.toString('latin1', o, o + 4);
  const off = b.readUInt32BE(o + 4), comp = b.readUInt32BE(o + 8), orig = b.readUInt32BE(o + 12), sum = b.readUInt32BE(o + 16);
  const raw = b.subarray(off, off + comp);
  const data = comp < orig ? zlib.inflateSync(raw) : raw;
  if (data.length !== orig) throw new Error('length mismatch ' + tag);
  tables.push({ tag, sum, data });
}
tables.sort((a, c) => (a.tag < c.tag ? -1 : 1));
let pow = 1, log = 0; while (pow * 2 <= n) { pow *= 2; log++; }
const head = Buffer.alloc(12 + 16 * n);
head.writeUInt32BE(flavor, 0); head.writeUInt16BE(n, 4);
head.writeUInt16BE(pow * 16, 6); head.writeUInt16BE(log, 8); head.writeUInt16BE(n * 16 - pow * 16, 10);
let off = head.length; const parts = [head];
tables.forEach((t, i) => {
  const o = 12 + i * 16;
  head.write(t.tag, o, 'latin1'); head.writeUInt32BE(t.sum, o + 4); head.writeUInt32BE(off, o + 8); head.writeUInt32BE(t.data.length, o + 12);
  const pad = (4 - (t.data.length % 4)) % 4;
  parts.push(t.data, Buffer.alloc(pad)); off += t.data.length + pad;
});
fs.writeFileSync(out, Buffer.concat(parts));
