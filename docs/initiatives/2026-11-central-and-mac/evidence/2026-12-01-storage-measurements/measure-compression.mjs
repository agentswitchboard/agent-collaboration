// Measure zstd ratios on real agent session logs: whole file, per row, and how much is images.
// Prints numbers only, never content.
import fs from 'node:fs';
import zlib from 'node:zlib';

const files = process.argv.slice(2);
const level = (n) => ({ params: { [zlib.constants.ZSTD_c_compressionLevel]: n } });
let tot = { raw: 0, whole3: 0, rows3: 0, imgB64: 0, imgCount: 0, rowsNoImg: 0, rowsNoImgZ: 0, lines: 0 };
const rowSizes = [];
for (const f of files) {
  const buf = fs.readFileSync(f);
  tot.raw += buf.length;
  tot.whole3 += zlib.zstdCompressSync(buf, level(3)).length;
  for (const line of buf.toString('utf8').split('\n')) {
    if (!line) continue;
    tot.lines++;
    const b = Buffer.from(line);
    const z = zlib.zstdCompressSync(b, level(3)).length;
    tot.rows3 += z;
    rowSizes.push(b.length);
    // base64 image payloads in Claude logs: "type":"base64","media_type":"image/...","data":"..."
    const re = /"media_type":"image\/[a-z]+","data":"([A-Za-z0-9+/=]+)"/g;
    let m, img = 0;
    while ((m = re.exec(line))) { img += m[1].length; tot.imgCount++; }
    tot.imgB64 += img;
    if (img === 0) { tot.rowsNoImg += b.length; tot.rowsNoImgZ += z; }
  }
}
rowSizes.sort((a, b) => a - b);
const q = (p) => rowSizes[Math.floor(p * (rowSizes.length - 1))];
const mb = (n) => (n / 1048576).toFixed(1) + ' MiB';
console.log(`files ${files.length}, rows ${tot.lines}, raw ${mb(tot.raw)}`);
console.log(`whole-file zstd-3: ${mb(tot.whole3)} (${(tot.raw / tot.whole3).toFixed(1)}x)`);
console.log(`per-row zstd-3:    ${mb(tot.rows3)} (${(tot.raw / tot.rows3).toFixed(1)}x)`);
console.log(`text-only rows per-row: ${(tot.rowsNoImg / tot.rowsNoImgZ).toFixed(1)}x`);
console.log(`images: ${tot.imgCount}, base64 ${mb(tot.imgB64)} = ${((100 * tot.imgB64) / tot.raw).toFixed(0)}% of raw`);
console.log(`row bytes p50 ${q(0.5)}, p90 ${q(0.9)}, p99 ${q(0.99)}, max ${rowSizes.at(-1)}`);
