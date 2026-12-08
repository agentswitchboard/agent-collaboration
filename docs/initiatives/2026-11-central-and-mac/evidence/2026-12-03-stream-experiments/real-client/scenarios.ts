// Writes the scenario JSON files the client-load binary replays. Synthetic content only.
// Usage: bun tmp/2026-12-03-first-principles-experiments/client-load/scenarios.ts <absolute output folder>
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const outDir = process.argv[2]!;
mkdirSync(outDir, { recursive: true });
const SESSION = "ses_exp0001";
const SEED = 7;
const high = { session: { verbosity: "high" } };
const write = (name: string, scenario: Record<string, unknown>): void => {
  writeFileSync(join(outDir, `${name}.json`), `${JSON.stringify({ name, sessionID: SESSION, ...scenario }, null, 2)}\n`);
};

// ---- A: open a session of N finished messages ------------------------------------------------------
for (const count of [20, 200, 2000, 10000]) {
  write(`A-open-${count}`, { history: { count, seed: SEED, mode: "eager" }, program: { kind: "open" } });
  write(`A-open-${count}-high`, { history: { count, seed: SEED, mode: "eager" }, config: high, program: { kind: "open" } });
  // Lazy history keeps the shim's own memory out of the process (used by D).
  write(`D-open-${count}-lazy`, { history: { count, seed: SEED, mode: "lazy" }, program: { kind: "open" } });
}

// ---- Live scenarios share one base: 18 finished messages, then the user message the turn answers ---
// 19 messages in total, so the first page of 20 holds the whole session and paging up loads nothing.
const liveBase = {
  history: { count: 18, seed: SEED, mode: "eager" },
  extraMessages: [{ id: "msg_live_user_01", type: "user", text: "Run the live scenario u0000001z" }],
};

// ---- B: live text as deltas for 20 seconds -----------------------------------------------------------
const rates: Array<[string, number, number]> = [
  ["47x23", 47, 23],
  ["363x5", 363, 5],
  ["2400x4", 2400, 4],
];
for (const [label, rate, chunkBytes] of rates)
  write(`B-deltas-${label}`, { ...liveBase, program: { kind: "deltas", rate, chunkBytes, durationMs: 20_000 } });

// ---- C: whole-text replacements only ----------------------------------------------------------------
// "The same reply": the 363 x 5 stream's text (1,815 bytes a second for 20 seconds), no deltas.
for (const intervalMs of [100, 500, 2000])
  write(`C-whole-${intervalMs}ms`, {
    ...liveBase,
    program: { kind: "snapshots", intervalMs, bytesPerSecond: 363 * 5, durationMs: 20_000, textStarted: true },
  });
// Harder: the fastest stream's text (9,600 bytes a second), replaced whole every 100 ms.
write("C-whole-100ms-fast", {
  ...liveBase,
  program: { kind: "snapshots", intervalMs: 100, bytesPerSecond: 2400 * 4, durationMs: 20_000, textStarted: true },
});
// Break attempt: no session.text.started at all.
write("C-whole-500ms-nostart", {
  ...liveBase,
  program: { kind: "snapshots", intervalMs: 500, bytesPerSecond: 363 * 5, durationMs: 6_000, textStarted: false },
});
const mixedBase = { kind: "mixed", rate: 363, chunkBytes: 5, phaseMs: [5000, 3000, 5000] };
write("C-mixed", { ...liveBase, program: { ...mixedBase, snapshotAfterGap: true, overlapTokens: 0 } });
// Break attempt: the deltas after the whole text repeat its last ten tokens.
write("C-mixed-overlap", { ...liveBase, program: { ...mixedBase, snapshotAfterGap: true, overlapTokens: 10 } });
// Control: the gap is never repaired by a whole text.
write("C-mixed-norepair", { ...liveBase, program: { ...mixedBase, snapshotAfterGap: false, overlapTokens: 0 } });
write("C-tool-late", { ...liveBase, program: { kind: "toolLate" } });
write("C-tool-late-high", { ...liveBase, config: high, program: { kind: "toolLate" } });
write("C-multiblock", { ...liveBase, config: high, program: { kind: "multiblock", secondBlockStarted: true } });
write("C-multiblock-nostart", { ...liveBase, config: high, program: { kind: "multiblock", secondBlockStarted: false } });
write("C-stale", { ...liveBase, program: { kind: "stale" } });

// ---- D: memory while older history loads -------------------------------------------------------------
write("D-pageup-10000-lazy", {
  history: { count: 10000, seed: SEED, mode: "lazy" },
  program: { kind: "pageup", targetMessages: 2000 },
});
write("D-pageup-10000-eager", {
  history: { count: 10000, seed: SEED, mode: "eager" },
  program: { kind: "pageup", targetMessages: 2000 },
});
write("D-home-2000-lazy", { history: { count: 2000, seed: SEED, mode: "lazy" }, program: { kind: "home" } });
