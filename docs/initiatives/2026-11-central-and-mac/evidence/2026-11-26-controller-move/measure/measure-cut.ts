import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join, normalize } from "node:path";

const pin = "ccc05d20b9bfa91b41ccfa9145c93b048ab48b61";
const crate = "codex_router_host";
const sourceRoot = "crates/codex-router-host/src";
const output = import.meta.dirname;
const acpCrates = new Set(["acp_client_runtime", "acp_provider_adapters", "agent_client_protocol"]);
const cutClasses = ["Controller", "Mixed", "ACP", "Claude on ACP", "Host"] as const;
type FileClass = typeof cutClasses[number];
type Location = { file: string; source: string };
type GraphNode = { id: string; kind: string; visibility: string };
type UseEdge = { from: string; to: string };
type Graph = { nodes: Map<string, GraphNode>; uses: UseEdge[]; owns: number; unknownEdges: string[] };
type Attribution = { file?: string; module?: string; reason: string };

const git = (...args: string[]) => execFileSync("git", args, { encoding: "utf8" });
if (git("rev-parse", "HEAD").trim() !== pin || git("status", "--porcelain")) {
  throw new Error("Expected a clean worktree at " + pin);
}
const tracked = git("ls-files", "-z", "--", sourceRoot).split("\0").filter(Boolean).sort();
const trackedFiles = new Set(tracked);
const compare = (a: string, b: string) => a < b ? -1 : a > b ? 1 : 0;
const load = (name: string) => readFileSync(join(output, name), "utf8");
const put = (name: string, value: string) => writeFileSync(join(output, name), value);

function fileClasses(): Map<string, { group: FileClass; source: string }> {
  const inventory = load("controller-move-inventory-8245c08c8.md");
  const firstTable = inventory.split("## 1. Files")[1]?.split("## 2.")[0];
  if (!firstTable) throw new Error("Inventory table 1 missing");
  const classNames = new Map<string, FileClass>([
    ["Controller logic", "Controller"], ["Mixed", "Mixed"], ["ACP harness", "ACP"],
    ["Claude ACP harness", "Claude on ACP"], ["Host composition", "Host"],
  ]);
  const previous = new Map<string, FileClass>();
  for (const row of firstTable.split("\n")) {
    const file = row.match(/^\| \[\x60([^`]+)\x60\]/)?.[1];
    if (!file?.startsWith(sourceRoot + "/")) continue;
    const group = classNames.get(row.split(" | ")[4]);
    if (!group || previous.has(file)) throw new Error("Unexpected inventory row " + file);
    previous.set(file, group);
  }
  const controllerOverrides = new Set([
    "session_owner_ingress.rs", "host_request_policy.rs", "external_provider_approval_context.rs",
    "external_provider_supervisor/harness_connection.rs",
  ].map(file => sourceRoot + "/" + file));
  return new Map(tracked.map(file => {
    if (controllerOverrides.has(file)) return [file, { group: "Controller", source: "Brief override" }];
    if (file === sourceRoot + "/external_provider_runtime.rs" ||
        file.startsWith(sourceRoot + "/external_provider_runtime/")) {
      return [file, { group: "ACP", source: "Brief runtime override" }];
    }
    const group = previous.get(file);
    return [file, { group: group ?? "Host", source: group ? "Inventory table 1" : "Brief default for unlisted files" }];
  }));
}

const quoted = String.raw`"(?:\\.|[^"\\])*"`;
const edgePattern = new RegExp("^\\s*(" + quoted + ") -> (" + quoted + ') \\[label="([^"]+)"');
const nodePattern = new RegExp("^\\s*(" + quoted + ") \\[label=(" + quoted + ").*// \"([^\"]+)\" node\\s*$");

function parseGraph(dot: string): Graph {
  if (!dot.startsWith("digraph {") || !dot.trimEnd().endsWith("}")) throw new Error("Incomplete DOT graph");
  const nodes = new Map<string, GraphNode>();
  const edges = new Map<string, UseEdge>();
  const unknownEdges: string[] = [];
  let owns = 0;
  for (const line of dot.split("\n")) {
    const edge = edgePattern.exec(line);
    if (edge) {
      const from = JSON.parse(edge[1]) as string;
      const to = JSON.parse(edge[2]) as string;
      if (edge[3] === "uses") edges.set(from + "\0" + to, { from, to });
      else if (edge[3] === "owns") owns++;
      else unknownEdges.push(line.trim());
      continue;
    }
    if (/^\s*"/.test(line) && line.includes(" -> ")) throw new Error("Unparsed edge: " + line);
    const node = nodePattern.exec(line);
    if (!node) continue;
    const id = JSON.parse(node[1]) as string;
    const label = (JSON.parse(node[2]) as string).split("|", 1)[0];
    const kind = node[3];
    const visibility = label.match(/^(external|pub(?:\([^)]*\))?)/)?.[0] ?? "not emitted";
    const existing = nodes.get(id);
    if (existing && (existing.kind !== kind || existing.visibility !== visibility)) {
      existing.kind = "ambiguous";
      existing.visibility = "ambiguous DOT labels";
    } else if (!existing) nodes.set(id, { id, kind, visibility });
  }
  if (!nodes.has(crate) || !edges.size || unknownEdges.length) throw new Error("Unsupported DOT layout");
  for (const edge of edges.values()) {
    if (!nodes.has(edge.from) || !nodes.has(edge.to)) throw new Error("Edge endpoint missing its node: " + edge.from + " -> " + edge.to);
  }
  return { nodes, uses: [...edges.values()], owns, unknownEdges };
}

// Rust tokens are consulted only for source locations of declarations. Never
// infer a dependency from a name or expression in source.
function rustTokens(source: string): string[] {
  const tokens: string[] = [];
  const token = /(?<space>\s+)|(?<line>\/\/[^\n]*)|(?<block>\/\*)|(?<raw>(?:br|cr|r)(?<hash>#*)")|(?<quoted>(?:b|c)?"(?:\\[\s\S]|[^"\\])*")|(?<char>b?'(?:\\(?:u\{[\da-fA-F_]+\}|x[\da-fA-F]{2}|.)|[^'\\\n])')|(?<id>(?:r#)?[\p{ID_Start}_][\p{ID_Continue}]*)|(?<punct>[\s\S])/uy;
  for (let offset = 0; offset < source.length;) {
    token.lastIndex = offset;
    const match = token.exec(source);
    if (!match?.groups) throw new Error("Cannot tokenize Rust at byte " + offset);
    const groups = match.groups;
    offset = token.lastIndex;
    if (groups.space || groups.line) continue;
    if (groups.block) {
      let depth = 1;
      while (depth && offset < source.length) {
        const next = source.slice(offset, offset + 2);
        if (next === "/*") { depth++; offset += 2; }
        else if (next === "*/") { depth--; offset += 2; }
        else offset++;
      }
      if (depth) throw new Error("Unterminated Rust block comment");
      continue;
    }
    if (groups.raw) {
      const end = '"' + groups.hash;
      const stop = source.indexOf(end, offset);
      if (stop < 0) throw new Error("Unterminated Rust raw string");
      offset = stop + end.length;
      tokens.push("<string>");
      continue;
    }
    tokens.push(groups.char ? "<char>" : match[0]);
  }
  return tokens;
}

function delimiters(tokens: string[]): Map<number, number> {
  const pairs = new Map<number, number>();
  const stack: number[] = [];
  const close: Record<string, string> = { ")": "(", "]": "[", "}": "{" };
  for (const [index, token] of tokens.entries()) {
    if (token === "(" || token === "[" || token === "{") stack.push(index);
    if (!Object.hasOwn(close, token)) continue;
    const start = stack.pop();
    if (start === undefined || tokens[start] !== close[token]) throw new Error("Unmatched Rust delimiter");
    pairs.set(start, index);
    pairs.set(index, start);
  }
  if (stack.length) throw new Error("Unclosed Rust delimiter");
  return pairs;
}

function* surface(tokens: string[], pairs: Map<number, number>, start: number, end: number) {
  for (let i = start; i < end; i++) {
    yield i;
    if (tokens[i] === "(" || tokens[i] === "[" || tokens[i] === "{") i = pairs.get(i) ?? i;
  }
}

function explicitPath(tokens: string[], pairs: Map<number, number>, keyword: number): string | undefined {
  let index = keyword - 1;
  if (tokens[index] === ")" && tokens[(pairs.get(index) ?? index) - 1] === "pub") {
    index = pairs.get(index)! - 1;
  }
  if (tokens[index] === "pub") index--;
  while (tokens[index] === "]") {
    const open = pairs.get(index)!;
    if (tokens[open - 1] !== "#") break;
    if (tokens[open + 1] === "path" && tokens[open + 2] === "=") {
      return JSON.parse(tokens[open + 3]) as string;
    }
    index = open - 2;
  }
}

function implTarget(tokens: string[], start: number, end: number): string | undefined {
  let angleDepth = 0;
  let lastName: string | undefined;
  for (let i = start; i < end; i++) {
    const word = tokens[i];
    if (word === "<") angleDepth++;
    else if (word === ">" && tokens[i - 1] !== "-") angleDepth--;
    else if (angleDepth === 0 && word === "where") break;
    else if (angleDepth === 0 && word === "for") lastName = undefined;
    else if (angleDepth === 0 && /^[\p{ID_Start}_][\p{ID_Continue}]*$/u.test(word)) lastName = word;
  }
  return lastName;
}

function locateNodes(graph: Graph) {
  const modules = new Map<string, Location>();
  const methods = new Map<string, Map<string, string>>();
  const moduleGaps: string[] = [];
  const loadedRust = new Map<string, { tokens: string[]; pairs: Map<number, number> }>();
  function readRust(file: string) {
    const cached = loadedRust.get(file);
    if (cached) return cached;
    const tokens = rustTokens(readFileSync(file, "utf8"));
    const parsed = { tokens, pairs: delimiters(tokens) };
    loadedRust.set(file, parsed);
    return parsed;
  }
  function visit(
    id: string, file: string, folder: string, relativePathFolder: string, source: string,
    start = 0, end?: number,
  ) {
    if (modules.has(id)) throw new Error("Ambiguous active module declaration: " + id);
    modules.set(id, { file, source });
    const {tokens, pairs} = readRust(file);
    const indexes = [...surface(tokens, pairs, start, end ?? tokens.length)];
    for (const [pos, i] of indexes.entries()) {
      if (tokens[i] === "mod") {
        const name = tokens[i + 1];
        const idChild = id + "::" + name;
        if (graph.nodes.get(idChild)?.kind !== "mod") continue;
        if (tokens[i + 2] === "{") {
          visit(idChild, file, join(folder,name), join(folder,name), "inline mod", i + 3, pairs.get(i + 2));
        } else if (tokens[i + 2] === ";") {
          const explicit = explicitPath(tokens, pairs, i);
          const candidates = explicit ? [join(relativePathFolder,explicit)] : [join(folder,name+".rs"),join(folder,name,"mod.rs")];
          const candidatesTracked = candidates.map(normalize).filter(candidate=>trackedFiles.has(candidate));
          if (candidatesTracked.length !== 1) {
            moduleGaps.push(idChild + " in " + file + " candidates " + candidates.join(", "));
            continue;
          }
          const child = candidatesTracked[0];
          const childDir = basename(child) === "mod.rs" ? dirname(child) : join(dirname(child),basename(child,".rs"));
          visit(idChild, child, childDir, dirname(child), explicit ? "path attribute" : "file module");
        }
      } else if (tokens[i] === "impl") {
        const open = indexes.slice(pos + 1).find(index => tokens[index] === "{" || tokens[index] === ";");
        if (open === undefined || tokens[open] !== "{") continue;
        const target = implTarget(tokens, i + 1, open);
        if (!target) continue;
        for (const j of surface(tokens, pairs, open + 1, pairs.get(open)!)) {
          if (tokens[j] !== "fn" || !/^[\w]+$/u.test(tokens[j+1] ?? "")) continue;
          const key = target + "::" + tokens[j + 1];
          const occurrences = methods.get(key) ?? new Map<string,string>();
          occurrences.set(file, id);
          methods.set(key, occurrences);
        }
      }
    }
  }
  visit(crate, sourceRoot+"/lib.rs", sourceRoot, sourceRoot, "library root");
  const attributed = new Map<string, Attribution>();
  const namedOwners = new Map<string, string[]>();
  for (const node of graph.nodes.values()) {
    if (!node.id.startsWith(crate+"::") || !["struct","enum","union","type"].includes(node.kind)) continue;
    const shortName = node.id.split("::").at(-1)!;
    const candidates = namedOwners.get(shortName) ?? [];
    candidates.push(node.id);
    namedOwners.set(shortName,candidates);
  }
  for (const node of graph.nodes.values()) {
    if (!(node.id === crate || node.id.startsWith(crate+"::"))) continue;
    const fullModule = modules.get(node.id);
    if (fullModule) {
      attributed.set(node.id, {file:fullModule.file,module:node.id,reason:fullModule.source});
      continue;
    }
    const parts = node.id.split("::");
    let module: string | undefined;
    let modulePath: Location | undefined;
    for (let i=parts.length-1; i>0; i--) {
      const prefix=parts.slice(0,i).join("::");
      if (graph.nodes.get(prefix)?.kind === "mod" || prefix === crate) {
        module=prefix;
        modulePath=modules.get(prefix);
        break;
      }
    }
    if (!modulePath || !module || node.kind === "mod" || node.kind === "ambiguous") {
      attributed.set(node.id,{module,reason:"no unique declaration file emitted or mapped"});
      continue;
    }
    const local = node.id.slice(module.length+2).split("::");
    if (local.length === 1) {
      attributed.set(node.id,{file:modulePath.file,module,reason:"canonical file module"});
      continue;
    }
    const topLevel = graph.nodes.get(module+"::"+local[0]);
    if (local.length === 2 && node.kind.includes("fn") && topLevel?.kind === "trait") {
      attributed.set(node.id,{file:modulePath.file,module,reason:"trait declaration file"});
      continue;
    }
    const methodFiles = methods.get(local.at(-2)+"::"+local.at(-1));
    const ownerCandidates = namedOwners.get(local[0]) ?? [];
    if (node.kind.includes("fn") && local.length === 2 && methodFiles?.size === 1 &&
        ownerCandidates.length === 1 && ownerCandidates[0] === module+"::"+local[0]) {
      const [file, declarationModule] = [...methodFiles][0];
      attributed.set(node.id,{file, module:declarationModule, reason:"unique matching explicit impl method"});
    } else {
      const methodReason = methodFiles?.size
        ? "impl declaration unresolved; candidate files: " + [...methodFiles.keys()].sort().join(", ")
        : "DOT names the canonical owner; explicit declaration file unavailable";
      attributed.set(node.id,{module,reason:methodReason});
    }
  }
  return { modules, attributed, moduleGaps };
}

const marks = String.fromCharCode(96);
const code = (text: string) => marks + text.replaceAll("|", "\\|") + marks;
const hostPath = (file: string) => file.replace(sourceRoot+"/", "");
const table = (headers: string[], rows: string[][]) => [
  "| " + headers.join(" | ") + " |",
  "| " + headers.map(() => "---").join(" | ") + " |",
  ...rows.map(row => "| " + row.join(" | ") + " |"),
  "",
].join("\n");
const bullets = (values: Iterable<string>) => [...values].sort(compare).map(code).join("<br>") || "—";
const rootCrate = (id: string) => id.split("::")[0];
const outside = new Set<FileClass>(["Host", "ACP", "Claude on ACP"]);
const classes = fileClasses();
const groupOf = (file?: string) => file ? classes.get(file)?.group : undefined;

type CutRow = { node: GraphNode; location: string; group: string; users: Set<string> };
function aggregate(graph: Graph, attributed: Map<string, Attribution>) {
  const outgoing = new Map<string, CutRow>();
  const incoming = new Map<string, CutRow>();
  const unresolved: {direction:string; edge:UseEdge; source:Attribution | undefined; target:Attribution | undefined}[] = [];
  const allFileEdges = new Map<string, Set<string>>();
  const edgesBySource = new Map<string, string[]>();
  const edgesByTarget = new Map<string, string[]>();
  function add(rows: Map<string,CutRow>, node: GraphNode, location: string, group: string, file: string) {
    const row = rows.get(node.id) ?? {node,location,group,users:new Set<string>()};
    row.users.add(file);
    rows.set(node.id,row);
  }
  for (const edge of graph.uses) {
    const source = attributed.get(edge.from);
    const target = attributed.get(edge.to);
    const to = graph.nodes.get(edge.to)!;
    const sourceGroup = groupOf(source?.file);
    const targetGroup = groupOf(target?.file);
    const external = rootCrate(edge.to);
    const isNamedAcp = acpCrates.has(external);
    const bySource = edgesBySource.get(edge.from) ?? [];
    bySource.push(edge.to);
    edgesBySource.set(edge.from,bySource);
    const byTarget = edgesByTarget.get(edge.to) ?? [];
    byTarget.push(edge.from);
    edgesByTarget.set(edge.to,byTarget);

    if (source?.file && target?.file && source.file !== target.file) {
      const files = allFileEdges.get(source.file) ?? new Set<string>();
      files.add(target.file);
      allFileEdges.set(source.file, files);
    }
    if (source?.file && sourceGroup === "Controller") {
      if (isNamedAcp) add(outgoing,to,external,external,source.file);
      else if (target?.file && targetGroup && outside.has(targetGroup)) {
        add(outgoing,to,target.file,targetGroup,source.file);
      } else if (target && !target.file) unresolved.push({direction:"Out",edge,source,target});
    } else if (source && !source.file && (isNamedAcp || (targetGroup && outside.has(targetGroup)))) {
      unresolved.push({direction:"Out, source class unresolved",edge,source,target});
    }
    if (target?.file && targetGroup === "Controller") {
      if (source?.file && sourceGroup && outside.has(sourceGroup)) {
        add(incoming,to,target.file,targetGroup,source.file);
      } else if (source && !source.file) unresolved.push({direction:"In",edge,source,target});
    } else if (target && !target.file && sourceGroup && outside.has(sourceGroup)) {
      unresolved.push({direction:"In, target class unresolved",edge,source,target});
    }
  }
  const cycles: [string,string][] = [];
  for (const [from, targets] of allFileEdges) {
    if (groupOf(from) !== "Controller") continue;
    for (const to of targets) {
      if (groupOf(to) !== "Controller" && allFileEdges.get(to)?.has(from)) cycles.push([from,to]);
    }
  }
  cycles.sort((a,b)=>compare(a[0],b[0]) || compare(a[1],b[1]));
  return {outgoing,incoming,unresolved,cycles,edgesBySource,edgesByTarget};
}

function aggregateByClass(rows: CutRow[], direction: "out" | "in") {
  const groups = new Map<string, Set<string>>();
  for (const row of rows) {
    const classes = direction === "out" ? [row.group] : [...row.users].map(file=>groupOf(file)!);
    for (const group of classes) {
      const items = groups.get(group) ?? new Set<string>();
      items.add(row.node.id);
      groups.set(group,items);
    }
  }
  return groups;
}

function report() {
  const productDot=load("product.dot");
  const supportDot=load("test-support.dot");
  const product=parseGraph(productDot);
  const support=parseGraph(supportDot);
  const {modules,attributed,moduleGaps}=locateNodes(support);
  const cut=aggregate(support,attributed);
  const rowOrder=(a: CutRow,b: CutRow)=>compare(a.location,b.location)||compare(a.node.id,b.node.id);
  const out=[...cut.outgoing.values()].sort(rowOrder);
  const inward=[...cut.incoming.values()].sort(rowOrder);
  const isModule=(row:CutRow)=>row.node.kind==="mod";
  const outCounts=aggregateByClass(out.filter(row=>!isModule(row)),"out");
  const inCounts=aggregateByClass(inward.filter(row=>!isModule(row)),"in");
  const groupCount=(group: FileClass)=>[...classes.values()].filter(row=>row.group===group).length;
  const graphFiles=new Set([...modules.values()].map(place=>place.file));
  const mixedFiles=tracked.filter(file=>groupOf(file)==="Mixed");
  const mixedItems=[...support.nodes.values()].filter(node=>node.kind!=="mod" && groupOf(attributed.get(node.id)?.file)==="Mixed");
  const mapDotClass=(id: string)=>{
    const local=attributed.get(id);
    if(local) return groupOf(local.file) ?? "Unknown Host file";
    const ext=rootCrate(id);
    return acpCrates.has(ext) ? ext : "Other extern";
  };
  const classList=(ids: string[]|undefined) => [...new Set((ids??[]).map(mapDotClass))].sort(compare).join(", ") || "—";
  const special="codex_router_host::provider_test_support::bind_scripted_provider";
  const same=productDot===supportDot;
  if (!same || !product.nodes.has(special) || !support.nodes.has(special)) {
    throw new Error("Feature readback differs from the recorded observation; update the report before quoting it");
  }
  const declaredModules=[...support.nodes.values()].filter(node=>node.id.startsWith(crate+"::")&&node.kind==="mod");
  const unlocatedModules=declaredModules.filter(node=>!modules.has(node.id)).map(node=>node.id).sort(compare);
  const modulesWithItems=new Set([...support.nodes.values()].flatMap(node=>{
    if (node.kind === "mod" || !node.id.startsWith(crate+"::")) return [];
    const nearest=attributed.get(node.id)?.module;
    return nearest ? [nearest] : [];
  }));
  const moduleOnly=declaredModules.filter(node=>!modulesWithItems.has(node.id)).sort((a,b)=>compare(a.id,b.id));
  const unknownLocal=[...attributed].filter(([,place])=>!place.file);
  const countRow=(label: string,n: number)=>[label,String(n)];
  const lines=[
    "# What crosses the controller cut",
    "",
    "Host pin " + code(pin) + " on " + code("feat/harness-connection-seam") + ". Classification input is inventory table 1 at design " + code("8245c08c8") + ", with the brief’s overrides.",
    "",
    "## File classes",
    "",
    "Paths are relative to " + code(sourceRoot) + ". All " + String(tracked.length) + " tracked source files are included, even when the graph has no active module for a file.",
    "",
    table(["File", "Class", "Class source", "File mapped from an emitted module"],tracked.map(file=>{
      const item=classes.get(file)!;
      return [code(hostPath(file)),item.group,item.source,graphFiles.has(file)?"yes":"—"];
    })),
    "## Graph receipts and coverage",
    "",
    "Run with " + code("cargo-modules 0.28.0") + ". No cfg-test selector, no item filters, and no extern filters. Owns edges are retained only in the raw files; only DOT uses edges enter the tables.",
    "",
    table(["Requested view", "Command", "Exit", "Raw graph", "Unique node IDs", "Unique uses edges"],[
      ["Product",code("cargo modules dependencies -p codex-router-host --lib"),"0","[product.dot](product.dot)",String(product.nodes.size),String(product.uses.length)],
      ["test-support",code("cargo modules dependencies -p codex-router-host --lib --features test-support"),"0","[test-support.dot](test-support.dot)",String(support.nodes.size),String(support.uses.length)],
    ]),
    "The two files are byte-identical. The nominal product graph contains " + code(special) +
      ", which is reached through the feature-or-test declaration at " + code("lib.rs:37–38") +
      ", and " + code("ExternalProviderRuntime::initialize_with_fixture_clock") +
      " is present despite its strict test-support gate at " + code("external_provider_runtime.rs:394–395") +
      ". The Host manifest lists its own dev-dependency with test-support and runtime-test-support. The tool disables cfg(test), and its output here still contains feature-gated test support. Product-only tables and counts are unavailable from this run. The tables below use the graph emitted for the explicit test-support command.",
    "",
    "cargo-modules 0.28.0 resolves module-scope definitions and walks parameter/return and field types. Its function walker stops after signature types. Trait interiors, enum variant declarations and constant declaration nodes are absent from the relevant builder walks. Foreign nodes carry the visibility label external without the declared visibility. The raw node ID is a canonical path with no source span. These tables describe emitted uses edges. Counts are limited to observed rows with identifiable physical paths, with unresolved endpoints retained separately.",
    "",
    "For an example of the distinction, " + code("external_provider_runtime.rs:534–543") +
      " names the ACP provider constructor only inside " + code("HarnessConnection::session_provider") +
      ". Resolving its signature types leaves that constructor call outside the graph. " +
      code("provider_startup_composition.rs:288") +
      " calls " + code("runtime.into_binding(identity)") +
      ". The graph has the method node and its owns edge, with zero uses edges targeting that method. DOT gives " +
      code("ExternalProviderSupervisor::drain_fixture_operation_tasks") +
      " the supervisor type’s canonical path, while its actual impl is in " +
      code("external_provider_supervisor/supervisor_named_points.rs:16") +
      ". The script reads Rust mod declarations and uniquely matching explicit impl declarations only to map those graph IDs to physical files. It does not extract dependency edges from Rust text. Multiple possible impl files, macro-expanded methods without a declaration span and other ambiguous locations remain unresolved.",
    "",
    "## Test-support graph",
    "",
    "### 1. Out of the controller",
    "",
    "Rows include the target class and all file-attributed controller users. A mod row is a module-level use. A foreign row gives its declaring crate and the emitted visibility label.",
    "",
    table(["Used graph item", "Declaring file or crate", "Class", "Kind", "Visibility", "Controller files using it"],out.map(row=>[
      code(row.node.id),code(hostPath(row.location)),row.group,row.node.kind,row.node.visibility,
      bullets([...row.users].map(hostPath)),
    ])),
    "### 2. Into the controller",
    "",
    table(["Used graph item", "Declaring file", "Kind", "Visibility", "Using files and classes"],inward.map(row=>[
      code(row.node.id),code(hostPath(row.location)),row.node.kind,row.node.visibility,
      [...row.users].sort(compare).map(file=>code(hostPath(file))+" ("+groupOf(file)+")").join("<br>"),
    ])),
    "### 3. Mixed files",
    "",
    "The graph cannot inventory every declaration and every body use needed for the prescribed would-move condition. That classification stops here. For each mixed file below, this is the observable projection: emitted item IDs that map to the file and the classes of their recorded outgoing and incoming uses. A dash is an empty recorded edge set.",
    "",
  ];
  for (const file of mixedFiles) {
    const nodes=mixedItems.filter(node=>attributed.get(node.id)?.file === file).sort((a,b)=>compare(a.id,b.id));
    lines.push("#### "+code(hostPath(file)),"");
    if (!nodes.length) lines.push("No emitted item with a mapped declaration file in this graph.", "");
    else lines.push(table(["Emitted item", "Kind", "Recorded uses classes", "Recorded using classes"],nodes.map(node=>[
      code(node.id),node.kind,classList(cut.edgesBySource.get(node.id)),classList(cut.edgesByTarget.get(node.id)),
    ])));
  }
  lines.push(
    "### 4. File pairs with uses in both directions",
    "",
    "Pairs are physical files recoverable in both directions from emitted edges. A compiler-resolved body-call cycle cannot be ruled in or out from this graph.",
    "",
    table(["Controller file", "Other file", "Other class"],cut.cycles.map(([from,to])=>[
      code(hostPath(from)),code(hostPath(to)),groupOf(to)!,
    ])),
    "### 5. Counts",
    "",
    table(["File class", "Files"],cutClasses.map(group=>countRow(group,groupCount(group)))),
    table(["Table 1 target class", "Distinct attributable non-module items"],[
      ...["Host","ACP","Claude on ACP",...acpCrates].map(group=>countRow(group,outCounts.get(group)?.size??0)),
      countRow("Total",out.filter(row=>!isModule(row)).length),
    ]),
    table(["Table 2 using class", "Distinct attributable non-module items"],[
      ...[...outside].map(group=>countRow(group,inCounts.get(group)?.size??0)),
      countRow("Union across classes",inward.filter(row=>!isModule(row)).length),
    ]),
    "A Table 2 item used by several classes contributes once to each applicable class and once to the union.",
    "",
    table(["Other observation", "Count"],[
      countRow("Table 1 mapped module-level rows",out.filter(isModule).length),
      countRow("Table 2 mapped module-level rows",inward.filter(isModule).length),
      countRow("Annotated mixed files", mixedFiles.length),
      countRow("Emitted non-module items with a mapped mixed declaration file",mixedItems.length),
      ["Mixed would-move and remaining item totals", "Unavailable"],
      countRow("Observed physical file pairs in Table 4",cut.cycles.length),
      countRow("Possibly crossing uses with unresolved physical endpoint below",cut.unresolved.length),
      countRow("All internal graph node IDs with unresolved physical file",unknownLocal.length),
      countRow("Active Host modules with mapped file or inline declaration",modules.size),
      countRow("Other emitted Host modules with unresolved physical file",unlocatedModules.length),
      countRow("Mapped Host modules with only module-level evidence",moduleOnly.length),
    ]),
    "No exact ACP-provider-adapters or agent-client-protocol target IDs in the table means the graph emitted none satisfying the recorded edge rule. It does not measure calls or source-level imports omitted by the walker.",
    "",
    "### Module-level and location gaps",
    "",
    "Modules below have no emitted item with a separately attributable declaration within that module. The edges shown are the module node’s own recorded uses and using nodes.",
    "",
    table(["Emitted module", "File", "Module uses", "Uses of module"],moduleOnly.map(node=>[
      code(node.id),code(hostPath(modules.get(node.id)?.file ?? "unmapped")),
      bullets(cut.edgesBySource.get(node.id)??[]),bullets(cut.edgesByTarget.get(node.id)??[]),
    ])),
    "The following uses may cross the cut. Each unresolved endpoint is left at its canonical graph ID and nearest module. It is excluded from the physical-file rows and counts.",
    "",
    table(["Direction", "Using graph node", "Used graph node", "Using location", "Used location"],cut.unresolved.map(item=>[
      item.direction,code(item.edge.from),code(item.edge.to),
      item.source?.file ? code(hostPath(item.source.file)) : (item.source?.module?code(item.source.module)+" · ":"")+(item.source?.reason??rootCrate(item.edge.from)),
      item.target?.file ? code(hostPath(item.target.file)) : (item.target?.module?code(item.target.module)+" · ":"")+(item.target?.reason??rootCrate(item.edge.to)),
    ])),
    "Every unresolved node location, module-file candidate and raw graph checksum is retained separately in [node-attribution.json](node-attribution.json) and [graph-digests.txt](graph-digests.txt).",
    "",
  );
  put("what-crosses-the-cut.md",lines.join("\n"));
  put("node-attribution.json",JSON.stringify({
    pin, modules:Object.fromEntries(modules),
    unresolvedNodes:Object.fromEntries(unknownLocal),moduleGaps,unlocatedModules,
    possiblyCrossing:cut.unresolved,
  },null,2)+"\n");
  const counts={
    pin,productOnly:"unavailable: identical graph with a test-support-gated node",
    graph:{nodes:support.nodes.size,uses:support.uses.length,owns:support.owns},
    fileClasses:Object.fromEntries(cutClasses.map(group=>[group,groupCount(group)])),
    out:Object.fromEntries(["Host","ACP","Claude on ACP",...acpCrates].map(group=>[group,outCounts.get(group)?.size??0])),
    outItems:out.filter(row=>!isModule(row)).length,
    outModules:out.filter(isModule).length,
    into:Object.fromEntries([...outside].map(group=>[group,inCounts.get(group)?.size??0])),
    intoItems:inward.filter(row=>!isModule(row)).length,
    intoModules:inward.filter(isModule).length,
    mixedFiles:mixedFiles.length,visibleMixedItems:mixedItems.length,mixedMoveCounts:"unavailable",
    observedFilePairs:cut.cycles.length, possiblyCrossingUnresolved:cut.unresolved.length,
    unknownLocalNodes:unknownLocal.length,mappedModules:modules.size,unlocatedModules:unlocatedModules.length,
    moduleOnly:moduleOnly.length,
  };
  put("counts.json",JSON.stringify(counts,null,2)+"\n");
  put("graph-digests.txt",execFileSync("shasum",["-a","256","product.dot","test-support.dot"],{cwd:output,encoding:"utf8"}));
  process.stdout.write(JSON.stringify(counts,null,2)+"\n");
}

report();
