import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { crc32, inflateSync } from "node:zlib";
import { writeTextPng } from "./preview-tui-pictures.ts";

test("both code pictures have valid RGB scanlines, checksums and upload sizes", (context) => {
  const dir = mkdtempSync(join(import.meta.dirname, "pictures-"));
  context.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const targetMinBytes of [0, 3_000_000]) {
    const word = targetMinBytes ? "BIGPIC3072" : "SMALLPIC7";
    const result = writeTextPng(join(dir, word + ".png"), word, { targetMinBytes });
    const png = readFileSync(result.path);
    assert.equal(png.length, result.bytes);
    assert.ok(
      targetMinBytes
        ? png.length >= targetMinBytes && png.length <= 3_600_000
        : png.length < 100_000,
    );
    assert.equal(png.subarray(0, 8).toString("hex"), "89504e470d0a1a0a");
    let offset = 8;
    for (const name of ["IHDR", "IDAT", "IEND"]) {
      const size = png.readUInt32BE(offset);
      const end = offset + 8 + size;
      assert.equal(png.toString("ascii", offset + 4, offset + 8), name);
      assert.equal(png.readUInt32BE(end), crc32(png.subarray(offset + 4, end)));
      if (name === "IHDR") {
        assert.equal(size, 13);
        assert.deepEqual([...png.subarray(24, 29)], [8, 2, 0, 0, 0]);
      } else if (name === "IEND") assert.equal(size, 0);
      else {
        const pixels = inflateSync(png.subarray(offset + 8, end));
        const stride = 1 + 3 * png.readUInt32BE(16);
        assert.equal(pixels.length, stride * png.readUInt32BE(20));
        for (let i = 0; i < pixels.length; i += stride) assert.equal(pixels[i], 0);
        assert.equal(pixels[1], 255);
        assert.equal(pixels[38 * stride + 1 + 36 * 3], 0);
      }
      offset = end + 4;
    }
    assert.equal(offset, png.length);
  }
});
