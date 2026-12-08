// Writes the scenario JSON files the link-hidden binary replays. Synthetic content only.
// Usage: bun tmp/2026-12-04-exp-link-hidden/scenarios.ts <absolute output folder>
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const outDir = process.argv[2]!;
mkdirSync(outDir, { recursive: true });
const base = {
  sessionID: "ses_exp0001",
  history: { count: 300, seed: 7, mode: "eager" },
  extraMessages: [{ id: "msg_live_user_01", type: "user", text: "Run the live scenario u0000001z" }],
  preDropMs: 8000,
  olderPages: 3,
};
const write = (name: string, scenario: Record<string, unknown>): void =>
  writeFileSync(join(outDir, `${name}.json`), `${JSON.stringify({ name, ...base, ...scenario }, null, 2)}\n`);
for (const outageMs of [3000, 30000, 120000]) {
  const s = `${outageMs / 1000}s`;
  for (const mode of ["control", "shown", "hidden-burst", "hidden-whole"]) write(`${mode}-${s}`, { mode, outageMs, prompt: "none" });
}
for (const prompt of ["P1", "P2"])
  for (const mode of ["control", "shown", "hidden-burst"]) write(`${mode}-30s-${prompt}`, { mode, outageMs: 30000, prompt });
for (const [suffix, extra] of [["plugin", { plugin: true }], ["toast", { toast: "default" }], ["toast35s", { toast: 35000 }]] as const)
  write(`hidden-burst-30s-${suffix}`, { mode: "hidden-burst", outageMs: 30000, prompt: "none", ...extra });
