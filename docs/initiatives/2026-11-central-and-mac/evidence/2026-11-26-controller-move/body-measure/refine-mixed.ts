import { readFileSync, writeFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { input, documents, rangeFile, ranges, equalTo, locate, readSource, locationRanges, fetch } from "./lsif-index.ts";
import { classes, classFor, usageMode, host, pin } from "./file-classes.ts";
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

const wantedKinds = new Set(["function", "method", "method (derived)", "type", "trait", "constant", "field", "variant"]);
const blockedClasses = new Set(["ACP", "Claude on ACP", "Host", "acp-client-runtime", "acp-provider-adapters", "agent-client-protocol"]);
const selectedClasses = new Set(["Controller", "Mixed"]);
const isItem = (d: Definition) => wantedKinds.has(d.kind);
const isQualifyingUser = (at: SourceLocation) => selectedClasses.has(classPath(at.file));
const sortedDefinitions = (ds: Definition[]) => ds.sort((a, b) => a.path.localeCompare(b.path) ||
  (a.at?.line ?? 0) - (b.at?.line ?? 0) || a.label.localeCompare(b.label));
const suffix = (f: string) => f.startsWith(host) ? f.slice(host.length) : f;

const selectedExamples = [
  { file: host + "session_owner_door.rs", line:148,
    parts: ["crate","binding_dispatch_permit","BindingUncertainty"] },
  { file: host + "external_provider_supervisor/provider_owner_prompt.rs", line:411,
    parts: ["crate","session_owner_storage","stop_reason"] },
  { file: host + "session_owner_door.rs", line:436,
    parts: ["acp_client_runtime","session_owner_task","OwnerTaskError"] },
];
function resolveExample(where: typeof selectedExamples[number]) {
  const at = {...where,column:1,text:""};
  const original = sourceLines(at.file)[at.line-1];
  const start = original.indexOf(where.parts.join("::"));
  if (start < 0) throw new Error("Source path changed at "+positionKey(at));
  const chain = where.parts.map((part,i) => {
    const column = start + 1 + where.parts.slice(0,i).reduce((sum,name)=>sum+name.length+2,0);
    const occurrences = locationRanges(where.file,where.line,part).map(fetch)
      .filter(hit=>hit.occurrence?.column===column);
    const found = [...new Set(occurrences.flatMap(x=>x.monikers.map(m=>m.identifier).filter(Boolean)))];
    if (found.length !== 1) throw new Error("Could not resolve "+part+" at "+positionKey(at)+": "+found.join(", "));
    const expected = i===0 ? "::crate" : "::"+part;
    if (!found[0]!.endsWith(expected)) throw new Error("Unexpected index symbol at "+positionKey(at)+" "+found[0]);
    return code(found[0]!);
  });
  return [link(at)+" · "+code(original.trim()),chain[0],chain[1],chain[2]];
}
const exampleRows = selectedExamples.map(resolveExample);

const locationsByFile = new Map<string, {point: SourceLocation; offset:number; dependencies: Set<string>}[]>();
for (const [key, dependencies] of edgesByOccurrence) {
  const match = key.match(/^(.*):(\d+):(\d+)$/);
  if (!match || classes.get(match[1])?.kind !== "Mixed") continue;
  const [,file,line,column] = match;
  const point = {file,line:Number(line),column:Number(column),text:""};
  if (!locationsByFile.has(file)) locationsByFile.set(file,[]);
  locationsByFile.get(file)!.push({point,offset:byteOffset(point),dependencies});
}
const definitionsBySource = new Map([...defs.values()].filter(d=>d.at).map(d=>[positionKey(d.at!),d]));
type Holder = {definition: Definition; usedAt: SourceLocation[]};
type Outcome = "Would move" | "Held" | "Unresolved";
type MixedRow = {
  owner: Item; location: SourceLocation; useMode: "product" | "test";
  outcome: Outcome; outgoing: Holder[]; conflictingReaders: SourceLocation[];
  unknown: Holder[]; allDependencies: Definition[]; allUsers: SourceLocation[];
  oldRoot: string[];
};

function hasUnknownKind(d: Definition) {
  return d.kind === "index symbol, declaration syntax unavailable";
}
function holdersAt(uses: Map<string,Holder>) {
  return [...uses.values()].sort((a,b)=>a.definition.path.localeCompare(b.definition.path)||
    (a.definition.at?.line??0)-(b.definition.at?.line??0)||a.definition.label.localeCompare(b.definition.label));
}
const allMixed: MixedRow[] = [];
for (const [file, facts] of classes) {
  if (facts.kind !== "Mixed") continue;
  const occurrences = locationsByFile.get(file) ?? [];
  for (const owner of syntax(file)) {
    const location = {file,line:owner.line,column:owner.column,text:owner.name};
    const own = definitionsBySource.get(positionKey(location));
    const found = new Map<string,Holder>();
    for (const use of occurrences) {
      if (use.offset < owner.start || use.offset >= owner.end) continue;
      for (const key of use.dependencies) {
        if (key===own?.key) continue;
        const definition = defs.get(key);
        if (!definition) continue;
        if (!found.has(key)) found.set(key,{definition,usedAt:[]});
        found.get(key)!.usedAt.push(use.point);
      }
    }
    const all = holdersAt(found);
    const allUsers = [...(own?.users.values()??[])];
    const allDependencies = all.map(x=>x.definition).filter(isItem);
    const outgoing = all.filter(x=>isItem(x.definition)&&blockedClasses.has(defClass(x.definition)));
    const unknown = all.filter(x=>hasUnknownKind(x.definition)&&blockedClasses.has(defClass(x.definition)));
    const conflictingReaders = isItem(own ?? {kind:owner.kind} as Definition) ? allUsers.filter(at=>!isQualifyingUser(at)) : [];
    const outcome: Outcome = outgoing.length || conflictingReaders.length ? "Held" :
      unknown.length || (!own && !all.length) ? "Unresolved" : "Would move";
    allMixed.push({owner,location,useMode:mode(location),outcome,outgoing,unknown,conflictingReaders,allDependencies,
      allUsers: isItem(own ?? {kind:owner.kind} as Definition) ? allUsers : [],
      oldRoot: all.map(x=>x.definition.label).filter(label=>label==="codex_router_host::crate"||label==="acp_client_runtime::crate"),
    });
  }
}
const productMixed = allMixed.filter(row=>row.useMode==="product");
const productFiles = [...new Set(productMixed.map(row=>row.location.file))].sort();
const byProductFile = new Map(productFiles.map(file=>[file,productMixed.filter(row=>row.location.file===file)]));
const itemName = (row: MixedRow) => code((row.owner.owner ? row.owner.owner+"::" : "")+row.owner.name);
function classNames(values: string[]) { return [...new Set(values)].sort().join(", ") || "—"; }
function refInItem(uses: SourceLocation[]) {
  const unique = [...new Map(uses.map(at=>[positionKey(at),at])).values()].sort((a,b)=>a.line-b.line||a.column-b.column);
  return "at "+unique.map(at=>link(at)).join(", ");
}
function byDeclaringFile(holders: Holder[]) {
  if (!holders.length) return "—";
  const groups = new Map<string,Holder[]>();
  for (const holder of holders) {
    const key=holder.definition.path;
    if (!groups.has(key)) groups.set(key,[]);
    groups.get(key)!.push(holder);
  }
  return [...groups].map(([file,group])=>code(suffix(file))+" · "+group.map(({definition,usedAt})=>
    itemLabel(definition)+" ("+definition.kind+", "+defClass(definition)+") "+decl(definition)+" "+refInItem(usedAt)).join("<br>")).join("<br>");
}
function countOutcomes(rows: MixedRow[]) {
  const counts = { "Would move":0, Held:0, Unresolved:0 };
  for (const row of rows) counts[row.outcome]++;
  return counts;
}
const countsAll = countOutcomes(allMixed), countsProduct = countOutcomes(productMixed);
const acpItems = sortedDefinitions([...defs.values()].filter(d=>isItem(d)&&defClass(d)==="acp-client-runtime"&&
  [...d.users.values()].some(at=>isQualifyingUser(at)&&mode(at)==="product")));
const acpRefs = (d: Definition) => [...d.users.values()].filter(at=>isQualifyingUser(at)&&mode(at)==="product");
const acpUnknown = sortedDefinitions([...defs.values()].filter(d=>hasUnknownKind(d)&&defClass(d)==="acp-client-runtime"&&
  [...d.users.values()].some(at=>isQualifyingUser(at)&&mode(at)==="product")));
const rootCounts = Object.fromEntries(["codex_router_host::crate","acp_client_runtime::crate"].map(root=>[root,{
  productOwners: productMixed.filter(row=>row.oldRoot.includes(root)).length,
  nowWouldMove: productMixed.filter(row=>row.oldRoot.includes(root)&&row.outcome==="Would move").length,
}]));
const matrixRows = allMixed.map(row=>{
  const otherReaders = row.conflictingReaders.length?refs(row.conflictingReaders):"—";
  return [itemName(row),row.owner.kind,link(row.location),row.useMode,
    classNames(row.allDependencies.map(defClass)),classNames(row.allUsers.map(a=>classPath(a.file))),row.outcome,
    byDeclaringFile(row.outgoing),otherReaders,byDeclaringFile(row.unknown)];
});
const perFileRows = productFiles.map(file=>{
  const rows = byProductFile.get(file)!;
  const count = countOutcomes(rows);
  return [link({file,line:1,column:1,text:""}),String(rows.length),String(count["Would move"]),String(count.Held),String(count.Unresolved)];
});

const report = [
  "# What holds the mixed files", "",
  "Pinned source "+code(pin)+". This refines Table 4 of the [body measurement](what-crosses-the-cut-in-bodies.md) using its existing "+code("index-1.88.lsif")+". The recorded index validation still applies.", "",
  "## Path-token checks", "",
  "Each source line below has three separate LSIF occurrences. The first two qualify the final item. The class of the final item controls whether its reference holds anything back.", "",
  table(["Pinned source","Crate-root occurrence","Module-path occurrence","Item occurrence"],exampleRows), "",
  table(["Former holding token","Product items that mentioned it","Those items now marked Would move"],
    Object.entries(rootCounts).map(([key,n])=>[code(key),String(n.productOwners),String(n.nowWouldMove)])), "",
  "## Refined Table 4 by item", "",
  "The declaration rows follow the original table. Only indexed references to functions, methods (including derived methods), types, traits, constants, fields and variants can hold an item. Crate roots, modules and macros do not count as holding occurrences. An indexed item in a blocked declaring class holds its caller. An indexed user outside Controller and Mixed can also hold the named item. A row with no index evidence or with unresolved dependency kind and no confirmed holder is marked Unresolved. A declaration can be held by test references. The product-only ACP table below filters the uses themselves.", "",
  table(["Item","Kind","Declaration","Mode","Referenced item classes","User classes","Result","Outgoing holders by declaring file","Incoming holding references","Unresolved dependency kind"],matrixRows), "",
  "## Mixed product files", "",
  "The first measurement's class list and product/test rules yield "+productFiles.length+" Mixed product files at this pin, compared with 19 in the request. The other "+([...classes.values()].filter(c=>c.kind==="Mixed").length-productFiles.length)+" Mixed files are test files. The class list explicitly assigns "+code("external_provider_runtime.rs")+" to ACP under its runtime override. [File classes](what-crosses-the-cut-in-bodies.md#file-classes)", "",
  table(["File","Product items","Would move","Held","Unresolved"],perFileRows), "",
  "### Holding items by declaring file", "",
  "For an incoming reference, the declaration is the Mixed item being held. Its using locations are shown so an incoming hold is distinguishable from an outgoing dependency.", "",
  ...productFiles.flatMap(file=>{
    const rows = byProductFile.get(file)!.filter(row=>row.outcome==="Held");
    return ["#### "+code(suffix(file)),"",rows.length ? table(["Held item","Holding item and declaring file","Incoming uses"],
      rows.map(row=>[itemName(row)+" "+link(row.location),byDeclaringFile(row.outgoing),row.conflictingReaders.length?refs(row.conflictingReaders):"—"])) :
      "No held product items in the indexed evidence.", ""];
  }),
  "## Product uses of ACP Runtime items", "",
  "Includes Controller and Mixed product references from imports, signatures and bodies. The LSIF resolves the item identities. Rows follow declaration file and line.", "",
  table(["ACP Runtime item","Kind","Visibility","Declaration","Controller and Mixed product uses"],
    acpItems.map(d=>[itemLabel(d),d.kind,code(d.visibility),decl(d),refs(acpRefs(d))])), "",
  ...(acpUnknown.length ? [ "### ACP Runtime locations with unresolved item kind", "",
    table(["Index entry","Declaration link","Product uses"],acpUnknown.map(d=>[itemLabel(d),decl(d),refs(acpRefs(d))])), "" ] : []),
  "## Counts and reproduction", "",
  table(["Subset","Items","Would move","Held","Unresolved"],[
    ["All Mixed declarations",String(allMixed.length),String(countsAll["Would move"]),String(countsAll.Held),String(countsAll.Unresolved)],
    ["Product declarations",String(productMixed.length),String(countsProduct["Would move"]),String(countsProduct.Held),String(countsProduct.Unresolved)],
  ]), "",
  "ACP Runtime product references cover **"+acpItems.length+" declared items** and "+
    acpItems.reduce((sum,d)=>sum+acpRefs(d).length,0)+" reference occurrences across "+
    new Set(acpItems.map(d=>d.path)).size+" declaring files and "+
    new Set(acpItems.flatMap(d=>acpRefs(d).map(at=>at.file))).size+" using files. The original index has no document for nine classified Host paths, as listed in the body measurement. The counts describe the original index's coverage.", "",
  "\x60\x60\x60sh", "out=tmp/2026-11-26-controller-move/body-measure",
  'node --max-old-space-size=9600 "$out/refine-mixed.ts" "$out/index-1.88.lsif" "$out/validated.json"',
  "\x60\x60\x60", "",
].join("\n");
const counts = {all:{items:allMixed.length,...countsAll},product:{files:productFiles.length,items:productMixed.length,...countsProduct},
  acp:{items:acpItems.length,referenceOccurrences:acpItems.reduce((sum,d)=>sum+acpRefs(d).length,0),
    declaringFiles:new Set(acpItems.map(d=>d.path)).size,usingFiles:new Set(acpItems.flatMap(d=>acpRefs(d).map(at=>at.file))).size,unknownKind:acpUnknown.length},roots:rootCounts};
writeFileSync(resolve(output,"what-holds-the-mixed-files.md"),report);
writeFileSync(resolve(output,"mixed-refinement-counts.json"),JSON.stringify(counts,null,2)+"\n");
console.log(JSON.stringify(counts));
