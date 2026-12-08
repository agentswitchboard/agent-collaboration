import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  arithmetic, exists, firstMiss, journey, key, links, parseCsv, pathForOracle, read, root,
  seeds, snapshot, stacks, steps, target, targets, type Journey, type Link, type Row, type Snapshot, type Step,
} from "./receipts.mts";

const modes = [
  "baseline", "no-loss", "small-preview", "newest-first", "first-window",
  "larger-flight", "held-window", "checked-focus", "no-waveform", "short-window", "quiet-resume", "renew-page", "quiet-read",
];
const cases = links.flatMap((link)=>stacks.flatMap(([engine,controller])=>seeds.map((seed)=>({link,engine,controller,seed}))));
const path = ({link,engine,controller,seed}: typeof cases[number], mode: string) =>
  `results/journey/${engine}-${controller}-${link}-${mode}-${seed}`;
const runs = Object.fromEntries(modes.map((mode)=>[mode,cases.map((spec)=>journey(path(spec,mode)))]));
const older = cases.map(({link,engine,controller,seed})=>
  journey(`../round6/results/main/${engine}-${controller}-${link}-full-${seed}`));

function number(row: Row, field: string) { return Number(row[field]); }
const elapsed = (row: Row) => +row.end_ms - +row.start_ms;
const ratio = (value: number) => value.toFixed(1)+"×";
const seconds = (value: number) => (value/1000).toFixed(3);
function range(values: number[], format: (item:number)=>string) {
  if (values.length === 0) return "—";
  const low = Math.min(...values), high = Math.max(...values);
  return low === high ? format(low) : format(low)+"–"+format(high);
}
const median = (values: number[]) =>
  values.length > 0 ? [...values].sort((a,b)=>a-b)[Math.floor((values.length-1)/2)] : undefined;
const val = (value: number|undefined) => value===undefined ? "—" : seconds(value);
function diff(start: Snapshot, end: Snapshot, metric: string) {
  return +end.values[metric] - +start.values[metric];
}
function clipped(row: Row|undefined) {
  return !row ? "—" : (row.result==="ok" ? "" : "≥")+seconds(elapsed(row));
}
const byFile = new Map<string, Row|undefined>();
function oracle(path: string) {
  if (byFile.has(path)) return byFile.get(path);
  assert(exists(path+".receipt"), path);
  let result: Row | undefined;
  if (/^exit=0$/m.test(read(path+".receipt"))) {
    const rows = parseCsv(read(path+".csv"));
    assert.equal(rows.length, 1, path);
    result = {...rows[0],path};
    assert(+result.elapsed_ms >= +result.first_byte_ms, path);
    if (result.complete === "true") {
      assert.equal(+result.received_bytes,
        arithmetic(result.link as Link,result.step as Step,+result.prefix).down, path);
      assert(+result.elapsed_ms>0, path);
    }
  }
  byFile.set(path, result);
  return result;
}
function isolated(link: Link, step: Step, seed: number, prefix: number, cursor?: string, loss = "loss") {
  return stacks.map(([engine,cc])=>oracle(pathForOracle(engine,cc,link,step,seed,prefix,loss,cursor)))
    .filter((run)=>run?.complete==="true").toSorted((a,b)=>number(a!,"elapsed_ms")-number(b!,"elapsed_ms")) as Row[];
}
type Comparison = {
  run: Journey; link: Link; step: Step; seed: number; first: boolean; row: Row; begin: Snapshot;
  end: Snapshot; prefix: number; clean: number; arithmetic: number;
  isolated: Row; seeded: Row; isolatedOwn?: Row;
};
const comparisons: Comparison[] = [];
const diagnostics = ["# Round 7 measurements", "",
  "OBSERVED — Seconds use the injected clock. A **≥** denotes censoring at the existing Round 6 deadline. A missing phase listed with no duration means no request existed. Arithmetic uses the original observed staged prefix for continuation. The isolated columns show the fastest completed controller per row and the same library/controller at the saved loss-state cursor.",
  "",
  "## Composed phases versus a single-stream transfer",
  "",
  "| Journey | Phase | First miss? | Start–end, s | Outcome | Arithmetic, s | Isolated matched, s | Isolated same controller, s | Ratio arithmetic / isolated | Fresh seed, s | Packet trace |",
  "|---|---|---|---:|---|---:|---:|---:|---:|---:|---|"];

let matchedQuinn = 0, matchedMisses = 0;
for (const [index, spec] of cases.entries()) {
  const run = runs.baseline[index];
  const first = firstMiss(run);
  if (first === firstMiss(older[index])) matchedMisses++;
  if (spec.engine === "quinn") {
    assert.equal(read(run.path+".csv"),read(older[index].path+".csv"),run.path);
    matchedQuinn++;
  }
  for (const step of Object.keys(steps) as Step[]) {
    const row = run.rows.get(steps[step]);
    const begin = snapshot(run, step, "start"), end = snapshot(run, step, "end");
    const head = `| [${key(run)}](${run.path}.trace) | ${step} | ${first===steps[step]?"yes":"—"} |`;
    if (!row || !begin || !end || (step==="resume" && begin.staged[3]===450000)) {
      diagnostics.push(head+` — | ${row?.result ?? "not reached"}${row?.result==="ok" ? " (already complete)" : ""} | — | — | — | — | — | no outstanding request for comparison |`);
      continue;
    }
    const prefix = step==="resume"?begin.staged[3]:0;
    const estimates = arithmetic(spec.link,step,prefix);
    const cursor = step==="open" ? undefined : begin.values.loss_cursor;
    const matched = isolated(spec.link,step,spec.seed,prefix,cursor);
    const seeded = isolated(spec.link,step,spec.seed,prefix);
    const loss0 = isolated(spec.link,step,spec.seed,prefix,undefined,"no-loss");
    assert(matched[0] && seeded[0] && loss0[0], key(run)+" "+step);
    assert(+loss0[0].elapsed_ms >= estimates.clean - 5, key(run)+" impossible clean time");
    const isolatedOwn = matched.find((item)=>item.engine===spec.engine&&item.cc===spec.controller);
    const marked = row.result==="ok"?"":"≥";
    const minutes = `${seconds(+row.start_ms)}–${seconds(+row.end_ms)}`;
    const firstReply = step==="focus" && +end.values.focus_at>begin.at
      ? ` · focus reply +${seconds(+end.values.focus_at-begin.at)} s; ${end.values.phone_b}/${end.values.focus_cut} session B fragments` : "";
    const details = `staged ${begin.staged.join("/") }→${end.staged.join("/")} · ${diff(begin,end,"page_block")} ms bulk gate · ${diff(begin,end,"page_pending")} ms writer pending · PTO ${diff(begin,end,"router_ptos")}/${diff(begin,end,"phone_ptos")} · ${(diff(begin,end,"fifo_us")/Math.max(1,diff(begin,end,"packets"))/1000).toFixed(1)} ms mean down FIFO${firstReply}`;
    diagnostics.push(head+` ${minutes} | ${row.result} | ${seconds(estimates.mean)} | [${seconds(+matched[0].elapsed_ms)} ${matched[0].engine}/${matched[0].cc}](${matched[0].path}.csv) | ${isolatedOwn ? seconds(+isolatedOwn.elapsed_ms):"—"} | ${marked}${ratio(elapsed(row)/estimates.mean)} / ${marked}${ratio(elapsed(row)/+matched[0].elapsed_ms)} | ${seconds(+seeded[0].elapsed_ms)} | ${details} |`);
    comparisons.push({run,link:spec.link,step,seed:spec.seed,first:first===steps[step],row,begin,end,prefix,
      clean:estimates.clean,arithmetic:estimates.mean,isolated:matched[0],seeded:seeded[0],isolatedOwn});
  }
}
console.log(`archived_same_first_miss=${matchedMisses}/24 quinn_csv_matches=${matchedQuinn}/12`);
console.log("oracle_files_read="+byFile.size);

console.log("column is step link: matched cells; arithmetic, isolated, ours success range, censored; first miss same-deadline and 1.5× tests");
for (const link of links) for (const step of Object.keys(steps) as Step[]) {
  const samples = comparisons.filter((sample)=>sample.link===link && sample.step===step);
  const misses = samples.filter((x)=>x.first);
  const markers = (x:Comparison) => `${key(x.run)}:${clipped(x.row)} / ${seconds(+x.isolated.elapsed_ms)}`;
  const filled = samples.filter((x)=>x.row.result==="ok");
  const later = samples.filter((x)=>x.row.result!=="ok");
  const match = (x:Comparison) => +x.isolated.elapsed_ms>=elapsed(x.row);
  const near = (x:Comparison) => elapsed(x.row)/+x.isolated.elapsed_ms<=1.5;
  console.log(`${step} ${link}: n=${samples.length} arithmetic ${range(samples.map(x=>x.arithmetic),seconds)} iso ${range(samples.map(x=>+x.isolated.elapsed_ms),seconds)} ours ${range(filled.map(x=>elapsed(x.row)),seconds)} plus ${later.length} at ${range(later.map(x=>elapsed(x.row)),seconds)} ratios ok ${range(filled.map(x=>elapsed(x.row)/+x.isolated.elapsed_ms),ratio)} misses ${range(later.map(x=>elapsed(x.row)/+x.isolated.elapsed_ms),ratio)}; first ${misses.length}, iso also misses ${misses.filter(match).length}, lower bound within 1.5× ${misses.filter(near).length}; ${misses.map(markers).join("; ")}`);
}
const all = comparisons.filter((x)=>x.first && x.link==="worse");
console.log("worse_first_miss_lower_bound_above_1_5="+all.filter((x)=>elapsed(x.row)/+x.isolated.elapsed_ms>1.5).length+"/"+all.length);

diagnostics.push("", "## Full target scores by variant", "",
  "OBSERVED — Each link has 12 journeys. Each of the four studied phases keeps the original threshold. Later dependent phases can move when an earlier phase succeeds or fails. Check individual rows and first misses before interpreting total scores.", "",
  "| Variant | Link | Entire journey | Cold window | Three pages | Continuation | Focus B | First misses |",
  "|---|---|---:|---:|---:|---:|---:|---|");
for (const mode of modes) {
  for (const link of links) {
    const group = runs[mode].filter((_,i)=>cases[i].link===link);
    const scores = (Object.keys(steps) as Step[]).map((step)=>group.filter((run)=>target(run,steps[step])==="ok").length);
    const misses = Map.groupBy(group,(run)=>run.exit!=="0"?"adapter error":firstMiss(run)??"none");
    const whole = misses.get("none")?.length??0;
    const name = [...misses].map(([step,subset])=>`${step} ${subset.length}`).join(", ");
    diagnostics.push(`| ${mode} | ${link} | ${whole}/12 | ${scores.join(" | ")} | ${name} |`);
    console.log(`ARM ${mode} ${link} ${whole}/12 ${scores.join("/")} ${name}`);
  }
}

diagnostics.push("", "## Visible previews and all four phase results in each variant", "",
  "OBSERVED — Byte-capped and newest-row readiness are independent of completing all three pages. Their times start from the three-page demand. The cached-window marker comes from a pre-seeded fixture preview, while the scored open and focus still wait for the real stream.", "",
  "| Journey | First unmet original target | Open | First page preview / newest row, s | Three pages | Resume | Focus B |",
  "|---|---|---:|---|---:|---:|---:|");
for (const mode of modes) for (const run of runs[mode]) {
  const base = snapshot(run,"read","start"), end = snapshot(run,"read","end");
  const ready = base && end ? end.preview[0].map((at)=>at>0 ? seconds(at-base.at):"—").join(" / ") : "—";
  diagnostics.push(`| [${key(run)}](${run.path}.${run.exit==="0"?"csv":"err"}) | ${firstMiss(run)??"none"} | ${clipped(run.rows.get(steps.open))} | ${ready} | ${clipped(run.rows.get(steps.read))} | ${clipped(run.rows.get(steps.resume))} | ${clipped(run.rows.get(steps.focus))} |`);
}
for (const mode of modes) for (const link of links) {
  const samples = runs[mode].filter((_,i)=>cases[i].link===link);
  const page = samples.flatMap((run)=>{
    const base=snapshot(run,"read","start"), end=snapshot(run,"read","end");
    return base && end ? [end.preview[0].map((at)=>at>0?at-base.at:NaN)] : [];
  });
  const preview = page.map(([p])=>p).filter(Number.isFinite), newest=page.map(([,n])=>n).filter(Number.isFinite);
  const open = samples.flatMap((run)=>run.rows.get(steps.open)?.result==="ok" ? [elapsed(run.rows.get(steps.open)!)] : []);
  const focus = samples.flatMap((run)=>run.rows.get(steps.focus)?.result==="ok" ? [elapsed(run.rows.get(steps.focus)!)] : []);
  console.log(`TIME ${mode} ${link} open_med=${val(median(open))} focus_med=${val(median(focus))} visible_preview=${preview.length}/${page.length} ${val(median(preview))} newest=${newest.length}/${page.length} ${val(median(newest))}`);
}
diagnostics.push("", "## First misses preserved from Round 6", "",
  "| Original | First miss | Round 7 first miss |", "|---|---|---|");
for (const [index,run] of older.entries()) {
  diagnostics.push(`| [${key(run)}](${run.path}.csv) | ${firstMiss(run)??"none"} | ${firstMiss(runs.baseline[index])??"none"} |`);
}
writeFileSync(join(root,"TABLES.md"),diagnostics.join("\n")+"\n");

const manifest = read("oracle-cells.txt").trim().split("\n");
assert.equal(manifest.length, 436);
assert.equal(new Set(manifest).size, manifest.length);
const oracleReceipts = manifest.map((cell) => {
  const [engine,cc,link,step,seed,prefix,loss,cursor] = cell.split(" ");
  return oracle(pathForOracle(engine,cc,link as Link,step as Step,+seed,+prefix,loss,cursor));
});
assert(oracleReceipts.every((row) => row !== undefined));
const limited = oracleReceipts.filter((row) => row!.complete === "false");
assert(limited.every((row) => +row!.elapsed_ms === 45_000));
for (const run of runs["no-loss"]) {
  assert.equal(firstMiss(run), undefined, key(run));
  for (const step of Object.keys(steps) as Step[]) {
    assert.equal(snapshot(run,step,"end")?.values.burst_loss, "0", key(run)+" "+step);
  }
}
const allJourneys = Object.values(runs).flat();
console.log(`verified_journeys=${allJourneys.length} in_flight_errors=${allJourneys.filter((run)=>run.exit!=="0").length} verified_oracles=${oracleReceipts.length} oracle_timeouts=${limited.length}`);
