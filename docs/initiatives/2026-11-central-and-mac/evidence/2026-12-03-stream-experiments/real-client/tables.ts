// Prints the result tables in NOTES.md from the summary.json files that analyze.ts wrote.
// Usage: bun tables.ts <runs folder>
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

type Row = Record<string, any>;
const root = process.argv[2]!;
const all: Row[] = readdirSync(root)
  .filter((name) => existsSync(join(root, name, "summary.json")))
  .map((name) => JSON.parse(readFileSync(join(root, name, "summary.json"), "utf8")));
const runsOf = (scenario: string): Row[] => all.filter((row) => row.scenario === scenario);
const median = (values: number[]): number => {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length % 2 ? sorted[middle]! : (sorted[middle - 1]! + sorted[middle]!) / 2;
};
const tidy = (value: number): string => (Math.abs(value) >= 100 ? String(Math.round(value)) : String(Math.round(value * 10) / 10));
/** "median / worst" for one metric across a scenario's runs. Worst = largest. */
const cell = (runs: Row[], key: string): string => {
  const values = runs.map((run) => run[key]).filter((value): value is number => typeof value === "number");
  if (values.length === 0) return "n/a";
  return `${tidy(median(values))} / ${tidy(Math.max(...values))}`;
};
const load = (runs: Row[]): string => {
  const values = runs.flatMap((run) => [run.load1Start, run.load1End]).filter((value) => typeof value === "number");
  return `${tidy(Math.min(...values))} to ${tidy(Math.max(...values))}`;
};
function table(title: string, scenarios: string[], columns: Array<[string, string]>): void {
  console.log(`\n${title}\n`);
  console.log(`| Scenario | Runs | ${columns.map(([heading]) => heading).join(" | ")} | Load (1 min) |`);
  console.log(`|---|---|${columns.map(() => "---").join("|")}|---|`);
  for (const scenario of scenarios) {
    const runs = runsOf(scenario);
    if (runs.length === 0) continue;
    console.log(`| ${scenario} | ${runs.length} | ${columns.map(([, key]) => cell(runs, key)).join(" | ")} | ${load(runs)} |`);
  }
}
const lengths = [20, 200, 2000, 10000];
const openColumns: Array<[string, string]> = [
  ["Spawn to first page request (ms)", "spawnToFirstPageRequestMs"],
  ["Screen start to first page request (ms)", "tuiRunToFirstPageRequestMs"],
  ["Shim history build (ms)", "historyBuildMs"],
  ["Page build (ms)", "firstPageBuildMs"],
  ["Page bytes", "firstPageBytes"],
  ["Request to body read (ms)", "firstPageBodyDrainedMs"],
  ["Page request to marker on pane (ms)", "firstPageRequestToMarkerVisibleMs"],
  ["Spawn to marker on pane (ms)", "spawnToMarkerVisibleMs"],
  ["Screen start to marker on pane (ms)", "tuiRunToMarkerVisibleMs"],
];
table("A, default verbosity (median / worst)", lengths.map((count) => `A-open-${count}`), openColumns);
table("A, high verbosity (median / worst)", lengths.map((count) => `A-open-${count}-high`), openColumns);
table("A, lazy history, run later under heavier load (median / worst)", [20, 10000].map((count) => `D-open-${count}-lazy`), openColumns);
const streams = ["B-deltas-47x23", "B-deltas-363x5", "B-deltas-2400x4"];
table("B, delay from send to pane (median / worst)", streams, [
  ["Events sent", "eventsSent"],
  ["Text bytes", "textBytes"],
  ["Sent per second, lowest", "sentEventsPerSecondMin"],
  ["Largest send burst", "worstSendBurst"],
  ["Per-second marker delay, median (ms)", "secondMarkerDelayP50Ms"],
  ["Per-second marker delay, worst (ms)", "secondMarkerDelayWorstMs"],
  ["Every token: median (ms)", "delayP50Ms"],
  ["Every token: 95th (ms)", "delayP95Ms"],
  ["Every token: worst (ms)", "delayWorstMs"],
  ["Tokens never seen", "tokensNeverSeenByPoller"],
  ["Poll period (ms)", "pollPeriodP50Ms"],
]);
table("B, cost (median / worst)", streams, [
  ["CPU idle before (% of a core)", "cpuPercentIdleBefore"],
  ["CPU during stream (% of a core)", "cpuPercentStreamMean"],
  ["CPU, worst quarter second (%)", "cpuPercentStreamWorstQuarterSecond"],
  ["Shim send cost (% of wall)", "shimEmitPercentOfWall"],
  ["Loop delay, worst (ms)", "loopDelayWorstMs"],
  ["Footprint at start (MB)", "footprintMbStreamStart"],
  ["Footprint at end (MB)", "footprintMbStreamEnd"],
  ["ps RSS at end (MB)", "psRssMb@stream-end"],
]);
const whole = ["C-whole-100ms", "C-whole-500ms", "C-whole-2000ms", "C-whole-100ms-fast"];
table("C, whole-text replacements only (median / worst)", whole, [
  ["Whole texts sent", "wholeTextsSent"],
  ["Largest (bytes)", "largestWholeTextBytes"],
  ["Bytes sent in events", "eventBytesSent"],
  ["Never shown", "wholeTextsWhoseEndWasNeverSeen"],
  ["Delay median (ms)", "wholeTextDelayP50Ms"],
  ["Delay 95th (ms)", "wholeTextDelayP95Ms"],
  ["Delay worst (ms)", "wholeTextDelayWorstMs"],
  ["Longest poll gap (ms)", "pollPeriodMaxMs"],
  ["Panes not matching a sent text", "pollsShowingATextNeverSent"],
  ["Most such panes in a row", "textNeverSentMostConsecutivePolls"],
  ["Step panes checked", "stepPanesChecked"],
  ["CPU during stream (%)", "cpuPercentStreamMean"],
]);
table("D, memory (MB, median / worst)", ["D-open-20-lazy", "D-open-10000-lazy", "A-open-20", "A-open-10000", "D-pageup-10000-lazy", "D-pageup-10000-eager", "D-home-2000-lazy"], [
  ["Footprint, opened", "footprintMb@opened"],
  ["JS heap, opened", "heapUsedMb@opened"],
  ["ps RSS, opened", "psRssMb@opened"],
  ["Messages loaded", "messagesServed@loaded"],
  ["Footprint, loaded", "footprintMb@loaded"],
  ["JS heap, loaded, after GC", "heapUsedMb@loaded-after-gc"],
  ["ps RSS, loaded", "psRssMb@loaded"],
  ["Footprint, back at bottom", "footprintMb@returned-to-bottom-after-gc"],
  ["JS heap, back at bottom, after GC", "heapUsedMb@returned-to-bottom-after-gc"],
  ["Seconds to load", "loadSeconds"],
]);
