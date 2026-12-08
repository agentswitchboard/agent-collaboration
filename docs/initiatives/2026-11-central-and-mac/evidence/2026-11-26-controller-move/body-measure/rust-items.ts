import { spawnSync } from "node:child_process";

const definitions: Record<string, RegExp> = {
  function_item: /\bfn\s+((?:r#)?\w+)/,
  function_signature_item: /\bfn\s+((?:r#)?\w+)/,
  struct_item: /\bstruct\s+((?:r#)?\w+)/,
  enum_item: /\benum\s+((?:r#)?\w+)/,
  trait_item: /\btrait\s+((?:r#)?\w+)/,
  type_item: /\btype\s+((?:r#)?\w+)/,
  associated_type: /\btype\s+((?:r#)?\w+)/,
  const_item: /\bconst\s+((?:r#)?\w+)/,
  static_item: /\bstatic\s+(?:mut\s+)?((?:r#)?\w+)/,
  mod_item: /\bmod\s+((?:r#)?\w+)/,
  field_declaration: /(?:^|\s)((?:r#)?\w+)\s*:/,
  enum_variant: /^((?:r#)?\w+)/,
  union_item: /\bunion\s+((?:r#)?\w+)/,
  macro_definition: /macro_rules!\s*((?:r#)?\w+)/,
};
const kinds: Record<string, string> = {
  function_item: "function", function_signature_item: "function", struct_item: "type",
  enum_item: "type", trait_item: "trait", type_item: "type", associated_type: "type",
  const_item: "constant", static_item: "constant", mod_item: "module",
  field_declaration: "field", enum_variant: "variant", union_item: "type", macro_definition: "macro",
};
const rules = [...Object.keys(definitions), "impl_item", "block", "declaration_list"].map(kind => [
  "id: " + kind, "language: Rust", "severity: hint", "rule:", "  kind: " + kind, "",
].join("\n")).join("---\n");

type SyntaxNode = { text: string; ruleId: string; range: {
  start: { line: number; column: number }; end: { line: number; column: number };
  byteOffset: { start: number; end: number };
} };
export type Item = {
  kind: string; name: string; owner: string; visibility: string;
  line: number; column: number; start: number; end: number; bodyStart?: number; signature: string;
};
const cache = new Map<string, Item[]>();

export function readItems(file: string, src: string): Item[] {
  if (cache.has(file)) return cache.get(file)!;
  const run = spawnSync("ast-grep", ["scan", "--stdin", "--json=compact", "--inline-rules", rules],
    { input: src, encoding: "utf8", maxBuffer: 128 * 1024 * 1024 });
  if (run.error || (run.status ?? 2) > 1) throw new Error(file + " " + (run.error ?? run.stderr));
  const nodes = JSON.parse(run.stdout || "[]") as SyntaxNode[];
  const scopes = nodes.filter(n => ["impl_item", "trait_item", "enum_item", "struct_item", "union_item"].includes(n.ruleId));
  const itemList: Item[] = [];
  const buf = Buffer.from(src);
  for (const n of nodes) {
    const match = definitions[n.ruleId]?.exec(n.text);
    if (!match) continue;
    const name = match[1].replace(/^r#/, "");
    const namePos = match.index + match[0].indexOf(match[1]);
    const beforeName = n.text.slice(0, namePos).split("\n");
    const nameLine = n.range.start.line + beforeName.length;
    const nameColumn = beforeName.at(-1)!.length + 1 + (beforeName.length === 1 ? n.range.start.column : 0);
    const {start, end} = n.range.byteOffset;
    const parent = scopes.filter(other => other.range.byteOffset.start < start && other.range.byteOffset.end > end)
      .sort((a, b) => b.range.byteOffset.start - a.range.byteOffset.start)[0];
    const owner = parent?.ruleId === "impl_item"
      ? (parent.text.split("{", 1)[0].match(/\b(?:impl(?:<[^>]+>)?|for)\s+(?:\w+::)*([A-Z]\w*)/g)?.at(-1)?.match(/([A-Z]\w*)$/)?.[1] ?? "")
      : (parent && definitions[parent.ruleId]?.exec(parent.text)?.[1]) || "";
    let kind = kinds[n.ruleId];
    if (kind === "function" && parent && ["impl_item", "trait_item"].includes(parent.ruleId)) kind = "method";
    const body = nodes.find(child => child.range.byteOffset.end === end && child.range.byteOffset.start > start &&
      ((["function_item"].includes(n.ruleId) && child.ruleId === "block") ||
       (["mod_item", "trait_item"].includes(n.ruleId) && child.ruleId === "declaration_list")));
    const signature = (body ? buf.subarray(start, body.range.byteOffset.start).toString() : n.text).trim();
    const visibility = n.text.match(/^\s*pub(?:\s*\([^)]*\))?/)?.[0].trim() ??
      (parent?.ruleId === "trait_item" ? "trait item, no explicit qualifier" :
        parent?.ruleId === "enum_item" ? "inherits enum, no explicit qualifier" : "private");
    itemList.push({ kind, name, owner, visibility, line: nameLine, column: nameColumn, start, end,
      bodyStart: body?.ruleId === "block" ? body.range.byteOffset.start : undefined, signature });
  }
  cache.set(file, itemList);
  return itemList;
}
