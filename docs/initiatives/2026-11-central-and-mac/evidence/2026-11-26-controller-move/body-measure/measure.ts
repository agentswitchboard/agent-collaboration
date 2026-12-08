import { readFileSync, writeFileSync } from "node:fs";
import { resolve, dirname, relative } from "node:path";
import { input, documents, rangeFile, ranges, equalTo, locate, readSource, fetch } from "./lsif-index.ts";
import { earlier, classes, added, classFor, classTable, usageMode, host, pin } from "./file-classes.ts";
import { readItems, type Item } from "./rust-items.ts";

const output = dirname(input);
const receipt = process.argv[3];
if (!receipt) throw new Error("Pass the validated check receipt.");
const gates = JSON.parse(readFileSync(receipt, "utf8"));
if (gates.verdict !== "pass") throw new Error("The index validation receipt did not pass.");

type SourceLocation = NonNullable<ReturnType<typeof locate>>;
type Definition = {
  key: string; label: string; path: string; at: SourceLocation | undefined;
  kind: string; visibility: string; item: Item | undefined; users: Map<string, SourceLocation>;
};
const outsideHost = new Set(["Mixed", "ACP", "Claude on ACP", "Host"]);
const outTargets = new Set([...outsideHost, "acp-client-runtime", "acp-provider-adapters", "agent-client-protocol"]);
const defs = new Map<string, Definition>();
const edgesByOccurrence = new Map<string, Set<string>>();
const syntaxNeeded = new Map<string, Item[]>();
const classPath = (path: string) => classFor(path) ?? (path.startsWith("crates/") ? "Other workspace crate" : "Other");
const fileSource = (f: string) => readSource(resolve(f)).join("\n");
function syntax(file: string) {
  if (!syntaxNeeded.has(file)) {
    const text = fileSource(file);
    syntaxNeeded.set(file, text.length ? readItems(file, text) : []);
  }
  return syntaxNeeded.get(file)!;
}
function defClass(definition: Definition) {
  if (definition.at) {
    const entry = classFor(definition.path);
    if (entry) return entry;
  }
  return ["acp-client-runtime", "acp-provider-adapters", "agent-client-protocol"]
    .find(needle => definition.label.includes(needle) || definition.label.includes(needle.replaceAll("-", "_"))) ??
    (definition.at ? classPath(definition.at.file) : "External or unresolved declaration");
}
const positionKey = (at: SourceLocation) => [at.file, at.line, at.column].join(":");
const isTrackedHost = (f: string) => classes.has(f);
const inHost = (f: string) => isTrackedHost(f) || f.startsWith("crates/codex-router-host/tests/");
function sourceModule(symbol: string, at: SourceLocation, refs: SourceLocation[]) {
  const name = symbol.split("::").at(-1);
  if (!name || symbol.includes("::impl::")) return undefined;
  const candidates = [at, ...refs].filter(point => pointsAtModule(point, name)).flatMap(point => syntax(point.file)
    .filter(i => i.kind === "module" && i.name === name && i.line === point.line)
    .map(item => ({item, point: {...point, column:item.column, text:item.name}})));
  const unique = new Map(candidates.map(value => [positionKey(value.point), value]));
  return unique.size === 1 ? [...unique.values()][0] : undefined;
}
function sourceLines(file: string) { return readSource(resolve(file)); }
function pointsAtModule(at: SourceLocation, name: string) {
  return sourceLines(at.file)[at.line - 1]?.includes("mod " + name);
}
const offsets = new Map<string, number[]>();
function byteOffset(at: SourceLocation) {
  const lines = sourceLines(at.file);
  if (!offsets.has(at.file)) {
    let offset = 0;
    offsets.set(at.file, lines.map(s => {
      const start = offset;
      offset += Buffer.byteLength(s+"\n");
      return start;
    }));
  }
  return offsets.get(at.file)![at.line-1] + Buffer.byteLength((lines[at.line-1] ?? "").slice(0,at.column-1));
}
function isBody(at: SourceLocation) {
  const offset = byteOffset(at);
  return syntax(at.file).some(i => i.bodyStart !== undefined && i.bodyStart <= offset && offset < i.end);
}
const picked = new Set<number | string>();
for (const [r, doc] of rangeFile) {
  const path = documents.get(doc);
  if (!path?.startsWith(process.cwd() + "/crates/codex-router-host/")) continue;
  const result = equalTo.get(r) ?? r;
  if (picked.has(result) || !ranges.has(r)) continue;
  picked.add(result);
  const { occurrence, definitions, references, monikers } = fetch(r);
  const actualRefs = references.filter(Boolean) as SourceLocation[];
  // A next edge from a use and a linked definition are independent observations in LSIF.
  // Keep the requested package moniker even if the analyzer omits the source definition.
  if (occurrence && !definitions.some(at => at && positionKey(at) === positionKey(occurrence)) &&
      !actualRefs.some(at => positionKey(at) === positionKey(occurrence))) actualRefs.push(occurrence);
  const preferred = monikers.find(m => m.kind === "export") ?? monikers[0];
  const symbol = preferred?.identifier ?? "";
  const candidates = definitions.length ? definitions : symbol ? [undefined] : [];
  for (const at of candidates) {
    const ident = at?.text || symbol;
    if (!ident) continue;
    const key = at ? positionKey(at) : symbol;
    let definition = defs.get(key);
    if (!definition) {
      const relevant = at && (classFor(at.file) !== undefined);
      const items = relevant && at ? syntax(at.file) : [];
      const names = items.filter(i => i.line === at?.line && i.name === at.text);
      let item = names.find(i => i.column === at?.column) ?? (names.length === 1 ? names[0] : undefined);
      let sourceAt = at;
      const generated = !!(at && !item && symbol.includes("::impl::") && sourceLines(at.file)[at.line-1]?.includes("derive"));
      const crate = at?.line === 1 && symbol.endsWith("::crate");
      const externalModule = !!(at && !item && at.line === 1 && !symbol.includes("::impl::") && !crate);
      const tupleField = !!(at && !item && /::\d+$/.test(symbol));
      const module = at && externalModule && sourceModule(symbol, at, actualRefs);
      if (module) {
        item = module.item;
        sourceAt = module.point;
      }
      definition = {
        key, label: symbol || ((item?.owner ? item.owner + "::" : "") + ident),
        path: at?.file ?? "(index moniker without definition location)",
        at: sourceAt,
        kind: item?.kind ?? (generated ? "method (derived)" : externalModule ? "module" :
          crate ? "crate" : tupleField ? "field" : "index symbol, declaration syntax unavailable"),
        visibility: item?.visibility ?? (generated ? "derived, no source qualifier" :
          crate ? "crate root" : "unavailable in source record"), item, users: new Map(),
      };
      defs.set(key, definition);
    }
    for (const ref of actualRefs) {
      if (!inHost(ref.file) && !at?.file.startsWith(host)) continue;
      const refKey = positionKey(ref);
      if ((at && refKey === positionKey(at)) || (definition.at && refKey === positionKey(definition.at))) continue;
      definition.users.set(refKey, ref);
      if (!edgesByOccurrence.has(refKey)) edgesByOccurrence.set(refKey, new Set());
      edgesByOccurrence.get(refKey)!.add(key);
    }
  }
}
const out = [...defs.values()].filter(def => outTargets.has(defClass(def)) &&
  [...def.users.values()].some(at => classFor(at.file) === "Controller"));
const incoming = [...defs.values()].filter(def => defClass(def) === "Controller" &&
  [...def.users.values()].some(at => outsideHost.has(classFor(at.file) ?? "")));
const sorted = (data: Definition[]) => data.sort((a,b) => a.path.localeCompare(b.path) ||
  (a.at?.line ?? 0) - (b.at?.line ?? 0) || a.label.localeCompare(b.label));
const legacy = [new Map<string, Set<string>>(), new Map<string, Set<string>>()];
let priorSection = -1;
for (const line of readFileSync(earlier, "utf8").split("\n")) {
  if (line.startsWith("### 1. Out of the controller")) priorSection = 0;
  else if (line.startsWith("### 2. Into the controller")) priorSection = 1;
  else if (line.startsWith("###")) priorSection = -1;
  const match = line.match(/^\| \x60([^\x60]+)\x60 \| \x60([^\x60]+)\x60 /);
  if (priorSection < 0 || !match) continue;
  const [, path, home] = match;
  if (!legacy[priorSection].has(home)) legacy[priorSection].set(home, new Set());
  legacy[priorSection].get(home)!.add(path);
}
function legacyRelation(entry: Definition, table: number) {
  const klass = defClass(entry);
  const home = entry.path.startsWith(host) ? entry.path.slice(host.length) : klass.replaceAll("-", "_");
  const anchors = legacy[table].get(home);
  if (!anchors) return "absent";
  if (anchors.has(entry.label)) return "present";
  const name = entry.item?.name ?? entry.label.split("::").at(-1);
  const sameName = [...anchors].filter(a => a.endsWith("::"+name));
  if (!sameName.length) return "absent";
  const owner = entry.item?.owner;
  if (owner) {
    if (sameName.some(a => a.endsWith("::" + owner + "::" + name))) return "present";
    return "same file and name, identity unresolved";
  }
  return sameName.length === 1 ? "present" : "same file and name, identity unresolved";
}
const cell = (s: string) => s.replaceAll("|","&#124;").replaceAll("\n", "<br>");
const code = (s: string) => "\x60"+cell(s).replaceAll("\x60","&#96;")+"\x60";
const link = (at: SourceLocation) => "["+at.file+":"+at.line+"](https://github.com/agent-collaboration/agent-collaboration/blob/"+pin+"/"+at.file+"#L"+at.line+")";
const mode = (at: SourceLocation) => usageMode(at.file, at.line, fileSource(at.file));
const decl = (d: Definition) => d.at ? link(d.at) + (d.path === d.at.file ? "" : " · module file " + code(d.path)) : code(d.path);
const itemLabel = (d: Definition) => code(d.label);
function refs(values: SourceLocation[]) {
  const groups = new Map<string, { mode: string; kind: string; locations: SourceLocation[] }>();
  for (const at of values) {
    const sourceMode = mode(at);
    const key = at.file + ":" + sourceMode;
    const group = groups.get(key) ?? { mode: sourceMode, kind: classPath(at.file), locations: [] };
    group.locations.push(at);
    groups.set(key, group);
  }
  return [...groups.entries()].sort(([a],[b])=>a.localeCompare(b)).map(([,info]) => {
    const sorted = info.locations.sort((a,b)=>a.line-b.line||a.column-b.column);
    const lines = [...new Set(sorted.map(x=>x.line))];
    return link(sorted[0])+" · "+info.kind+" · "+info.mode+" · lines "+lines.join(", ");
  }).join("<br>");
}
function table(columns: string[], rows: string[][]) {
  const row = (cells: string[]) => "| " + cells.join(" | ") + " |";
  return [row(columns), row(columns.map(()=> "---")), ...rows.map(row)].join("\n");
}
const outRefs = (d: Definition) => [...d.users.values()].filter(at => classFor(at.file) === "Controller");
const inRefs = (d: Definition) => [...d.users.values()].filter(at => outsideHost.has(classFor(at.file) ?? ""));
const rows = (ds: Definition[], selector: (d: Definition) => SourceLocation[], n: number) =>
  sorted(ds).map(d => [itemLabel(d), d.kind, code(d.visibility), decl(d), defClass(d),
    d.at ? mode(d.at) : "unavailable", refs(selector(d)), legacyRelation(d,n),
    selector(d).some(isBody) ? "yes" : "no indexed function-body use"]);
const hostRefs = (d: Definition) => inRefs(d).filter(at => isTrackedHost(at.file) && classFor(at.file) === "Host" && mode(at) === "product");
const called = incoming.filter(d => hostRefs(d).length);
const mixedRows: string[][] = [];
const mixedCounts = { wouldMove:0, held:0, unavailable:0 };
const definitionsBySource = new Map([...defs.values()].filter(d=>d.at).map(d=>[positionKey(d.at!),d]));
const allOccurrencePositions = new Map<string, { point: SourceLocation; dependencies: Set<string> }[]>();
for (const [location, dependencies] of edgesByOccurrence) {
  const match = location.match(/^(.*):(\d+):(\d+)$/);
  if (!match || classes.get(match[1])?.kind !== "Mixed") continue;
  const [,file,line,col] = match;
  if (!allOccurrencePositions.has(file)) allOccurrencePositions.set(file, []);
  allOccurrencePositions.get(file)!.push({ point: {file,line:+line,column:+col,text:""}, dependencies });
}
for (const [file,facts] of classes) {
  if (facts.kind !== "Mixed") continue;
  const text = fileSource(file);
  const bw = text.split("\n");
  let offset = 0;
  const lineStart = bw.map(line => { const start = offset; offset += Buffer.byteLength(line+"\n"); return start; });
  const occurrences = (allOccurrencePositions.get(file) ?? []).map(x => ({
    ...x, offset: lineStart[x.point.line - 1] + Buffer.byteLength((bw[x.point.line - 1] ?? "").slice(0, x.point.column - 1)),
  }));
  for (const owner of syntax(file)) {
    const own = definitionsBySource.get(file+":"+owner.line+":"+owner.column);
    const dependsOn = new Map<string, Definition>();
    for (const where of occurrences) {
      if (where.offset < owner.start || where.offset >= owner.end) continue;
      for (const key of where.dependencies) {
        if (own?.key === key) continue;
        const dependency = defs.get(key);
        if (dependency) dependsOn.set(key,dependency);
      }
    }
    const depends = [...dependsOn.values()];
    const used = [...(own?.users.values() ?? [])];
    const directHolds = depends.filter(d => ["ACP","Claude on ACP","Host","acp-client-runtime","acp-provider-adapters","agent-client-protocol"].includes(defClass(d)));
    const holdsIn = used.filter(at => !["Controller","Mixed"].includes(classPath(at.file)));
    const inIndex = own || depends.length;
    const moving = Boolean(inIndex && !directHolds.length && !holdsIn.length);
    if (moving) mixedCounts.wouldMove++;
    else if (directHolds.length || holdsIn.length) mixedCounts.held++;
    else mixedCounts.unavailable++;
    const thisLoc = {file,line:owner.line,column:owner.column,text:owner.name};
    mixedRows.push([code((owner.owner?owner.owner+"::":"")+owner.name), owner.kind, code(owner.visibility), link(thisLoc), mode(thisLoc),
      [...new Set(depends.map(defClass))].sort().join(", ") || "No indexed dependency",
      [...new Set(used.map(at=>classPath(at.file)))].sort().join(", ") || "No indexed use",
      moving ? "Would move" : ([
        ...directHolds.map(d=>itemLabel(d)+" "+decl(d)),
        ...holdsIn.map(at=>link(at)),
      ].join("<br>") || "File/item coverage unavailable")]);
  }
}
const count = (data: string[]) => [...data.reduce((m,k)=>m.set(k,(m.get(k)??0)+1),new Map<string,number>())]
  .sort(([a],[b])=>a.localeCompare(b)).map(([key,total])=>[key,String(total)]);
const checksMarkdown = gates.markdown as string;
const commandMarkdown = gates.commands as string;
const indexedFiles = new Set([...documents.values()].map(path => relative(process.cwd(), path)));
const omitted = [...classes.entries()].filter(([f]) => !indexedFiles.has(f));
const omittedEvidence = new Map<string, [string, number, string]>([
  ["external_provider_supervisor/provider_error_category_test.rs", ["external_provider_supervisor/supervisor_test.rs", 883, "Debug-only module"]],
  ["external_provider_supervisor/provider_error_trace_capture.rs", ["external_provider_supervisor/provider_error_category_test.rs", 13, "Child of the missing debug-only module"]],
  ["external_provider_supervisor/tests/notice_handover_fence_test.rs", ["external_provider_supervisor/tests/managed_notice_test.rs", 5, "Debug-only module"]],
  ["external_provider_supervisor/tests/setting_work_interest_test.rs", ["external_provider_supervisor/tests/managed_notice_test.rs", 8, "Debug-only module"]],
  ["external_provider_supervisor/tests/steer_work_receipt_test.rs", ["external_provider_supervisor/tests/managed_notice_test.rs", 13, "Debug-only module"]],
  ["external_provider_supervisor/tests/work_offer_admission_test.rs", ["external_provider_supervisor/tests/managed_notice_test.rs", 16, "Debug-only module"]],
  ["lifecycle_owner/startup_diagnostic_tests.rs", ["lifecycle_owner/startup_convergence.rs", 224, "Test and debug-only module"]],
]);
const sourceRow = (file: string, line: number) => link({file,line,column:1,text:""});
const counts = {
  out: out.length, incoming: incoming.length, hostProduct: called.length, mixed: mixedRows.length,
  wouldMove: mixedCounts.wouldMove, held: mixedCounts.held, mixedUnindexed: mixedCounts.unavailable,
  outAbsent: out.filter(d=>legacyRelation(d,0)==="absent").length,
  inAbsent: incoming.filter(d=>legacyRelation(d,1)==="absent").length,
  outBodyAbsent: out.filter(d=>legacyRelation(d,0)==="absent" && outRefs(d).some(isBody)).length,
  inBodyAbsent: incoming.filter(d=>legacyRelation(d,1)==="absent" && inRefs(d).some(isBody)).length,
  outAmbiguous: out.filter(d=>legacyRelation(d,0).includes("unresolved")).length,
  inAmbiguous: incoming.filter(d=>legacyRelation(d,1).includes("unresolved")).length,
};
const rowHeader = ["Item", "Kind", "Visibility", "Declaration","Class","Declaration mode","Uses","Prior graph","Function-body use"];
const copiedSignature = (s: string) => "<pre>" + s.replaceAll("&", "&amp;").replaceAll("<", "&lt;")
  .replaceAll(">", "&gt;").replaceAll("|", "&#124;").replaceAll("\n", "&#10;") + "</pre>";
const report = [
  "# What crosses the controller cut inside bodies", "",
  "Source pin "+code(pin)+". Scope is the rust-analyzer index used by the validation below.", "",
  "## File classes", "", classTable(indexedFiles), "",
  added.length ? "New files read and classified Host are noted above." : "Every file at the measurement pin was in the earlier class table.", "",
  "References mark test filenames and folders, fixture filenames and modules, and source spans of inline test items or positive test-only feature gates. Host integration test files are Host test users. The Host product surface uses only Host-class files from the class table and product references within them.", "",
  "## Index checks", "", checksMarkdown, "",
  "## 1. Out of the controller", "", table(rowHeader,rows(out,outRefs,0)), "",
  "## 2. Into the controller", "", table(rowHeader,rows(incoming,inRefs,1)), "",
  "## 3. What Host product calls", "", table(["Item","Declaration","Signature","Host product uses"],
    sorted(called).map(d=>[itemLabel(d),decl(d),d.item ? copiedSignature(d.item.signature) : "Source declaration shape unavailable",refs(hostRefs(d))])), "",
  "## 4. Mixed files by item", "", table(["Item","Kind","Visibility","Declaration","Mode","Referenced classes","User classes","Result or holding reference"],mixedRows), "",
  "## 5. Counts", "", table(["Count","Rows"],Object.entries(counts).map(([key,n])=>[key,String(n)])), "",
  "### Table 1 by declaring class", "", table(["Class","Rows"],count(out.map(defClass))), "",
  "### Table 1 by kind", "", table(["Kind","Rows"],count(out.map(d=>d.kind))), "",
  "### Table 2 by using class", "", table(["Class","Rows"],count(incoming.flatMap(d=>[...new Set(inRefs(d).map(a=>classPath(a.file)))]))), "",
  "### Table 2 by kind", "", table(["Kind","Rows"],count(incoming.map(d=>d.kind))), "",
  "### Source and index reconciliation", "",
  "The auth reload's three pinned calls explicitly spell the standard-library path, and the index resolves them to Core. For module paths, the source directory or module file supplies the class, while the actual `mod` declaration can be in a differently classified parent. Those declaration tokens are excluded from reference counts. Rust-analyzer settings, target and feature selection bound the evidence. A missing entry is not a source proof of independence.", "",
  "The prior-graph comparison uses semantic monikers where they agree with the older graph, and declaration file or external crate plus the source item name and declaring owner to reconcile path spelling. This comparison creates no reference edges. The two BodyAbsent counts require an indexed use inside a function body. The broader Absent counts also include imports, signatures and changes since the older pin. The LSIF can give a module's file as the destination. The original module declaration is used when it appears in the same indexed reference result. Derived methods point to derive sites and have no written signature there. The mixed table flags declarations without indexed evidence.", "",
  "### Files missing from the index", "",
  "The output includes "+(classes.size-omitted.length)+" of "+classes.size+" classified Host source files. The class table retains all files.", "",
  table(["File","Class","Pinned source"],omitted.map(([file,facts]) => {
    const evidence = omittedEvidence.get(file.slice(host.length));
    return [sourceRow(file,1), facts.kind, evidence ?
      evidence[2]+" "+sourceRow(host+evidence[0],evidence[1]) :
      "No module declaration or explicit path found by exact stem search under Host source."];
  })), "",
  "## Script and commands", "", commandMarkdown, "",
  "Scripts beside this report are file-classes.ts, lsif-index.ts, check-index.ts, validate-checks.ts, rust-items.ts, and measure.ts.", "",
].join("\n");
writeFileSync(resolve(output, "what-crosses-the-cut-in-bodies.md"), report);
writeFileSync(resolve(output, "measurement-counts.json"), JSON.stringify(counts,null,2)+"\n");
console.log(JSON.stringify(counts));
