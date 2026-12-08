import { createReadStream, existsSync, readFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { relative, resolve } from "node:path";
import { spawnSync } from "node:child_process";

type Id = string | number;
type Position = { line: number; character: number };
type Record = {
  id: Id;
  type: string;
  label: string;
  uri?: string;
  outV?: Id;
  inV?: Id;
  inVs?: Id[];
  start?: Position;
  end?: Position;
  property?: string;
  document?: Id;
  kind?: string;
  identifier?: string;
  scheme?: string;
};

const input = process.argv[2];
if (!input) throw new Error("Pass the LSIF file.");
const workspace = process.cwd();
const documents = new Map<Id, string>();
const files = new Map<string, Id>();
const ranges = new Map<Id, Record>();
const rangeFile = new Map<Id, Id>();
const equalTo = new Map<Id, Id>();
const links = new Map<Id, Record[]>();
const vertices = new Map<Id, Record>();
const labels = new Map<string, number>();
const reverseNext = new Map<Id, Id[]>();
const graphKey = (v: Record) => v.type + ":" + v.label;
for await (const line of createInterface({ input: createReadStream(input), crlfDelay: Infinity })) {
  const value = JSON.parse(line) as Record;
  const key = graphKey(value);
  labels.set(key, (labels.get(key) ?? 0) + 1);
  if (value.type === "vertex") {
    if (value.label === "document" && value.uri) {
      const path = fileURLToPath(value.uri);
      documents.set(value.id, path);
      files.set(relative(workspace, path), value.id);
    } else if (value.label === "range") {
      ranges.set(value.id, value);
    } else if (["resultSet", "moniker", "definitionResult", "referenceResult"].includes(value.label)) {
      vertices.set(value.id, value);
    }
    continue;
  }
  if (value.outV === undefined) continue;
  if (value.label === "contains") {
    for (const contained of value.inVs ?? []) rangeFile.set(contained, value.outV);
  } else if (value.label === "next" && value.inV !== undefined) {
    equalTo.set(value.outV, value.inV);
    if (!reverseNext.has(value.inV)) reverseNext.set(value.inV, []);
    reverseNext.get(value.inV)!.push(value.outV);
  } else if (!["textDocument/hover", "packageInformation"].includes(value.label)) {
    if (!links.has(value.outV)) links.set(value.outV, []);
    links.get(value.outV)!.push(value);
  }
}
const contents = new Map<string, string[]>();
function readSource(path: string) {
  if (!existsSync(path)) return [];
  if (!contents.has(path)) contents.set(path, readFileSync(path, "utf8").split("\n"));
  return contents.get(path)!;
}
const byDocument = new Map<Id, Id[]>();
for (const [range, file] of rangeFile) {
  if (!byDocument.has(file)) byDocument.set(file, []);
  byDocument.get(file)!.push(range);
}
function locate(id: Id) {
  const range = ranges.get(id);
  const file = documents.get(rangeFile.get(id)!);
  if (!file || !range?.start || !range.end) return undefined;
  const { line, character } = range.start;
  const source = readSource(file)[line] ?? "";
  return {
    file: relative(workspace, file),
    line: line + 1,
    column: character + 1,
    text: range.end.line === line ? source.slice(character, range.end.character) : source.slice(character),
  };
}
function locationRanges(file: string, line: number, name: string) {
  const document = files.get(file);
  if (document === undefined) return [];
  return (byDocument.get(document) ?? []).filter(id => {
    const at = locate(id);
    return at?.line === line && at.text === name;
  });
}
function targets(id: Id, label: string) {
  return (links.get(id) ?? []).filter(x => x.label === label).flatMap(x => x.inV !== undefined ? [x.inV] : (x.inVs ?? []));
}
function closure(ids: Id[]) {
  const result = new Set(ids);
  const pending = [...ids];
  while (pending.length) {
    const id = pending.pop()!;
    const next = equalTo.get(id);
    if (next !== undefined && !result.has(next)) {
      result.add(next);
      pending.push(next);
    }
  }
  return result;
}
function fetch(id: Id) {
  const chain = closure([id]);
  const definitionResults = [...chain].flatMap(vertex => targets(vertex, "textDocument/definition"));
  const referenceResults = [...chain].flatMap(vertex => targets(vertex, "textDocument/references"));
  const monikers = [...chain].flatMap(vertex => targets(vertex, "moniker"))
    .map(vertex => vertices.get(vertex)).filter(Boolean);
  const definitionIds = [...new Set(definitionResults.flatMap(result => targets(result, "item")))];
  const refIds = new Set<Id>();
  const visited = new Set<Id>();
  const pending = [...referenceResults];
  while (pending.length) {
    const current = pending.pop()!;
    if (visited.has(current)) continue;
    visited.add(current);
    for (const edge of links.get(current) ?? []) {
      if (edge.label !== "item") continue;
      for (const child of edge.inVs ?? (edge.inV === undefined ? [] : [edge.inV])) {
        if (ranges.has(child)) {
          if (edge.property !== "definitions") refIds.add(child);
        } else if (vertices.get(child)?.label === "referenceResult") pending.push(child);
      }
    }
  }
  if (!referenceResults.length) {
    for (const vertex of chain)
      for (const alias of reverseNext.get(vertex) ?? [])
        if (ranges.has(alias)) refIds.add(alias);
  }
  for (const definition of definitionIds) refIds.delete(definition);
  return {
    occurrence: locate(id),
    monikers: monikers.map(x => ({ kind: x!.kind, identifier: x!.identifier, scheme: x!.scheme })),
    definitions: definitionIds.map(locate).filter(Boolean),
    references: [...refIds].map(locate).filter(Boolean),
  };
}

export { input, documents, files, ranges, rangeFile, equalTo, links, vertices, labels, reverseNext, byDocument, readSource, locate, locationRanges, targets, closure, fetch };
