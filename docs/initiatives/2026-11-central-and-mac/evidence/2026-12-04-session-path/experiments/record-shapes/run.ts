import assert from "node:assert/strict";
import { appendFileSync, mkdirSync, mkdtempSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runBenchmark } from "./benchmark.ts";
import { runCrashes } from "./crash-cases.ts";
import { shapes } from "./journey-data.ts";

const [mode = "", select = "all", repeatInput = "1", batchInput = "32",
  savePolicy = "save-progress", storage = "full-body"] = process.argv.slice(2);
assert(mode === "benchmark" || mode === "crash" || mode === "controls", "Use benchmark, crash, or controls");
const selected = select === "all" ? shapes : shapes.filter(shape => shape === select);
assert(selected.length > 0, "Unknown shape");
const lab = fileURLToPath(new URL("./out/", import.meta.url));
mkdirSync(lab, { recursive: true });
const outputDirectory = mkdtempSync(join(lab, `${mode}-`));
console.log(`Receipts in ${outputDirectory}`);

if (mode === "benchmark") {
  assert(savePolicy === "save-progress" || savePolicy === "finish-only");
  assert(storage === "full-body" || (storage === "reference-body" && select === "log"));
  const repeats = Number(repeatInput);
  const batchSize = Number(batchInput);
  assert(Number.isSafeInteger(repeats) && repeats >= 1 && repeats <= 5);
  assert(Number.isSafeInteger(batchSize) && batchSize >= 1 && batchSize <= 256);
  for (let repeat = 0; repeat < repeats; repeat += 1) {
    for (let index = 0; index < selected.length; index += 1) {
      const shape = selected[(index + repeat) % selected.length];
      assert(shape !== undefined);
      const caseDirectory = join(outputDirectory, `${repeat + 1}-${shape}`);
      mkdirSync(caseDirectory);
      const result = runBenchmark(caseDirectory, shape, batchSize, savePolicy, storage === "reference-body");
      const line = JSON.stringify({ repetition: repeat + 1, ...result });
      appendFileSync(join(outputDirectory, "benchmark.jsonl"), line + "\n");
      console.log(line);
    }
  }
} else if (mode === "crash") {
  await runCrashes(outputDirectory, selected);
} else {
  const { runControls } = await import("./controls.ts");
  runControls(outputDirectory, selected);
}
