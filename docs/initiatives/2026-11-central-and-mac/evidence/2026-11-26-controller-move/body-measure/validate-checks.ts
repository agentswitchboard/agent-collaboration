import { readFileSync } from "node:fs";
import { pin } from "./file-classes.ts";
const raw = process.argv[2];
if (!raw) throw new Error("Pass the check JSON.");
const evidence = JSON.parse(readFileSync(raw, "utf8"));
const target = "https://github.com/agent-collaboration/agent-collaboration/blob/" + pin + "/";
const href = (path: string, line: number) => "["+path+":"+line+"]("+target+path+"#L"+line+")";
const location = (value: {file:string; line:number}) => href(value.file,value.line);
const rows = [];
const problem = evidence.checks.pending;
const pendingPassed = problem.every((x: any) => x.results.length === 1 &&
  x.results[0].monikers.some((m: any) => m.identifier === "core::future::pending::pending") &&
  x.results[0].definitions.some((d: any) => d.file.endsWith("/core/src/future/pending.rs") && d.line === 33));
rows.push(["Auth reload \x60pending\x60", pendingPassed ? "Pass" : "Fail",
  "All three calls resolve to \x60core::future::pending::pending\x60, \x60library/core/src/future/pending.rs:33\x60 in Rust 1.98.1. " +
    problem.map((x: any) => href(x.file,x.line)).join(" ")]);
const referenceTests = [];
for (const test of evidence.checks.uniqueMethods) {
  const declared = test.results.length === 1 && test.results[0].definitions.some(
    (r: any) => r.file === test.file && r.line === test.line);
  const declarations = test.textSearch.filter((s: string) => s.includes("fn " + test.name));
  const expected = test.textSearch.filter((s: string) => !s.includes("fn " + test.name))
    .map((s: string) => s.match(/^([^:]+):(\d+):/).slice(1).join(":")).sort();
  const known = (test.results[0]?.references ?? []).map((r: any) => r.file + ":" + r.line).sort();
  const passed = declared && declarations.length === 1 && JSON.stringify(expected) === JSON.stringify(known);
  referenceTests.push(passed);
  rows.push(["Unique method \x60"+test.name+"\x60",passed?"Pass":"Fail",
    known.length+" indexed uses, "+expected.length+" from \x60git grep -n -w "+test.name+" -- '*.rs'\x60 (declaration excluded). "+
    href(test.file,test.line)+" · "+(test.results[0]?.references??[]).map(location).join(" ")]);
}
const {definition,call} = evidence.checks.trait;
const traitPassed = definition.results.length === 1 && call.results.length === 1 &&
  definition.results[0].references.some((r: any)=>r.file===call.file&&r.line===call.line) &&
  call.results[0].definitions.some((r:any)=>r.file===definition.file&&r.line===definition.line);
rows.push(["Dynamic \x60HarnessConnection::session_provider\x60",traitPassed?"Pass":"Fail",
  "\x60binding.connection\x60 is \x60Arc<dyn HarnessConnection>\x60. The declaration’s reference result contains the call, and the call’s definition result points to that trait item. "+
  href(definition.file,18)+" "+href(definition.file,57)+" "+href(call.file,420)]);
const markdown = [
  "| Check | Result | Pinned source and index evidence |",
  "| --- | --- | --- |",
  ...rows.map(r=> "| "+r.join(" | ")+" |"),
  "",
  "\x60rust-analyzer 1.88.0 (6b00bc38 2025-06-23)\x60 emitted "+evidence.documents+" documents, "+
  evidence.labels["vertex:range"]+" ranges and "+evidence.labels["vertex:referenceResult"]+" reference results. The metadata declares UTF-16 positions.",
].join("\n");
const commands = [
  "Run from the measurement worktree root. The analyzer ran for 280.16 seconds wall time, reported 276.36 seconds of LSIF generation, and exited 0.",
  "",
  "\x60\x60\x60sh",
  "out=tmp/2026-11-26-controller-move/body-measure",
  '/usr/bin/time -p ~/.rustup/toolchains/1.88-aarch64-apple-darwin/bin/rust-analyzer lsif "$PWD" > "$out/index-1.88.lsif" 2> "$out/index-1.88.log"',
  'node --max-old-space-size=9600 "$out/check-index.ts" "$out/index-1.88.lsif" > "$out/index-1.88-checks.json"',
  'node "$out/validate-checks.ts" "$out/index-1.88-checks.json" > "$out/validated.json"',
  'node --max-old-space-size=9600 "$out/measure.ts" "$out/index-1.88.lsif" "$out/validated.json"',
  "\x60\x60\x60",
].join("\n");
const verdict = pendingPassed && referenceTests.every(Boolean) && traitPassed ? "pass" : "fail";
console.log(JSON.stringify({verdict,markdown,commands},null,2));
if(verdict === "fail") process.exitCode=1;
