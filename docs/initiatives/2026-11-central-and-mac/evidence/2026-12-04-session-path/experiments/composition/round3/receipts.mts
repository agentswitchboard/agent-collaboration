import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const root = fileURLToPath(new URL(".", import.meta.url));
export const links = ["phone", "worse"] as const;
export const stacks = [["quinn", "cubic"], ["quinn", "bbr"], ["quiche", "cubic"], ["quiche", "bbr2"]] as const;
export const seeds = [29, 83, 181] as const;
export const steps = {
  open: "open-window",
  read: "read-three",
  resume: "resume-partial-page",
  focus: "focus-B-existing-stream",
} as const;
export const targets = [
  "open-window", "live-before-pages", "read-three", "ten-second-outage",
  "recover-wake-cut", "resume-partial-page", "page-before-focus", "focus-B-existing-stream",
  "focus-A-existing-stream", "interrupt-retry", "migration-page-started", "address-change",
  "second-device-window", "second-device-prompt", "second-device-page", "second-device-first-live",
  "independent-device-focus", "migrated-page-result", "home-demand-fence", "home-full-coverage",
  "return-to-bottom", "shared-action-log",
];
const alternatives = ["migrated-page-finish", "retry-on-existing-association", "migration-fresh-page"];

export type Link = typeof links[number];
export type Step = keyof typeof steps;
export type Row = Record<string, string>;

export const read = (rel: string) => readFileSync(join(root,rel),"utf8");
export const exists = (rel: string) => existsSync(join(root,rel));

export function parseCsv(contents: string): Row[] {
  const [header, ...lines] = contents.trim().split("\n");
  const fields = header.split(",");
  return lines.map((line) => {
    const cells = line.split(",");
    assert.equal(cells.length, fields.length, line);
    return Object.fromEntries(fields.map((field, i) => [field, cells[i]]));
  });
}

export function journey(path: string) {
  const exit = read(path+".receipt").match(/^exit=(\d+)$/m)?.[1];
  assert.notEqual(exit, undefined, path);
  if (exit !== "0") return { path, exit, rows: new Map<string, Row>(), trace: "" };
  const rows = parseCsv(read(path+".csv"));
  assert(rows.some((row) => row.step === "recover-wake-cut"), path);
  for (const row of rows) {
    assert(+row.end_ms >= +row.start_ms, path);
    assert(+row.phone_debt <= 65536 && +row.laptop_debt <= 65536, path);
  }
  const trace = read(path+".trace");
  const state = read(path+".state");
  const effects = +(trace.match(/\beffects=(\d+)\b/)?.[1] ?? Infinity);
  assert(effects <= 2, path);
  if (rows.some((row) => row.step === "shared-action-log" && row.result === "ok")) assert.equal(effects, 2, path);
  for (const line of state.split("\n").filter((line) => line.includes(",device,"))) {
    assert(+(line.match(/\bpeak_bulk=(\d+)/)?.[1] ?? Infinity) <= 65536, path);
    assert(+(line.match(/\bpeak_urgent=(\d+)/)?.[1] ?? Infinity) <= 9216, path);
  }
  return { path, exit, rows: new Map(rows.map((row) => [row.step, row])), trace };
}
export type Journey = ReturnType<typeof journey>;
export type Snapshot = {
  at: number;
  values: Row;
  staged: number[];
  preview: number[][];
};
export function snapshot(run: Journey, step: Step, when: "start"|"end"): Snapshot | undefined {
  const line = run.trace.split("\n").find((row) => row.includes("probe stage="+steps[step]+" when="+when+" "));
  if (!line) return;
  const [, , , , , at, note] = line.split(",", 7);
  const values: Row = Object.fromEntries(note.split(" ").slice(1).map((part) => part.split("=")));
  assert(values.loss_cursor, line);
  return {
    at: +at,
    values,
    staged: values.staged.split("/").map(Number),
    preview: values.preview.split("/").map((page)=>page.split(":").map(Number)),
  };
}

export function target(run: Journey, step: string) {
  if (step === "migrated-page-result") {
    return alternatives.some((part) => run.rows.get(part)?.result === "ok") ? "ok" : "migration_needs_retry";
  }
  return run.rows.get(step)?.result ?? "not reached";
}
export const firstMiss = (run: Journey) => targets.find((step) => target(run,step) !== "ok");
export const key = (run: Journey) => run.path.split("/").at(-1)!;

export function arithmetic(link: Link, step: Step, prefix: number) {
  const rate = link === "phone" ? 262144 : 131072;
  const rtt = link === "phone" ? 300 : 460;
  const loss = link === "phone" ? 0.05 : 0.14;
  const frame = 37;
  const missing = 450000-prefix;
  const down = {
    open: 2*frame+256,
    read: 90558+24*frame,
    resume: missing+Math.ceil(missing/4096)*frame,
    focus: 2*frame+256+5,
  }[step];
  const up = { open: 2*frame, read: 3*frame, resume: frame, focus: frame }[step];
  const turn = (step === "open" ? 3 : 1)*rtt;
  const bulk = 1000*(down/rate+up/1048576);
  const clean = turn+bulk;
  return { down, up, clean, mean: turn+bulk/(1-loss) };
}

export function pathForOracle(engine: string, controller: string, link: Link, step: Step, seed: number, prefix: number, loss: string, cursor?: string) {
  return "results/oracle/"+[engine,controller,link,step,seed,prefix,loss,cursor].filter((field)=>field!==undefined).join("-");
}
