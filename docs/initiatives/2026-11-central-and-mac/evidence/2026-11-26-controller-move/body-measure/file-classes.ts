import { readFileSync } from "node:fs";
import { execFileSync, spawnSync } from "node:child_process";

export const pin = "f12b3f8531479cef0946c547e2a6dc9b8d0b2a10";
export const host = "crates/codex-router-host/src/";
export const earlier = "/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-11-26-controller-move/measure/what-crosses-the-cut.md";

export type FileClass = "Controller" | "Mixed" | "ACP" | "Claude on ACP" | "Host" |
  "acp-client-runtime" | "acp-provider-adapters" | "agent-client-protocol";
export type FileEntry = { kind: FileClass; reason: string; earlierLine?: number; firstLine?: string };

const prior = readFileSync(earlier, "utf8").split("\n");
const priorClasses = new Map<string, FileEntry>();
for (const [index, row] of prior.entries()) {
  if (row === "## Graph receipts and coverage") break;
  const cells = row.split(" | ");
  if (!cells[0]?.startsWith("| \x60") || cells.length < 4) continue;
  const file = cells[0].slice(3, -1);
  if (!file.endsWith(".rs")) continue;
  priorClasses.set(host + file, { kind: cells[1] as FileClass, reason: cells[2], earlierLine: index + 1 });
}
const hostFiles = execFileSync("git", ["ls-tree", "-r", "--name-only", pin, host], { encoding: "utf8" })
  .trim().split("\n").filter(f => f.endsWith(".rs"));

export const classes = new Map<string, FileEntry>();
export const added = [];
for (const file of hostFiles) {
  const short = file.slice(host.length);
  const base = priorClasses.get(file);
  if (/^(binding_dispatch_permit|session_store_dispatch|session_close_evidence)(?:_tests?)?\.rs$/.test(short) ||
      /^operation_machines(?:\/|(?:_tests?)?\.rs$)/.test(short)) {
    classes.set(file, { kind: "Controller", reason: "Lead’s override", earlierLine: base?.earlierLine });
  } else if (base) {
    classes.set(file, base);
  } else {
    const src = execFileSync("git", ["show", pin + ":" + file], { encoding: "utf8" }).split("\n");
    const first = src.slice(0, 14).find(s => s.trim())?.trim() ?? "";
    classes.set(file, { kind: "Host", reason: "New since graph pin", firstLine: first });
    added.push(file);
  }
}

export function classFor(file: string): FileClass | undefined {
  const local = classes.get(file);
  if (local) return local.kind;
  for (const pkg of ["acp-client-runtime", "acp-provider-adapters", "agent-client-protocol"] as const) {
    if (file.includes("/" + pkg + "/") || file.startsWith("crates/" + pkg + "/") ||
        file.includes("/" + pkg + "-")) return pkg;
  }
  if (file.startsWith("crates/codex-router-host/tests/")) return "Host";
  return undefined;
}

type Attribute = { text: string; range: { byteOffset: { start: number; end: number }; start: { line: number }; end: { line: number } } };
type Module = Attribute & { ruleId: string };
const spans = new Map<string, [number, number][]>();
const inlineRules = ["attribute_item", "mod_item", "function_item", "impl_item", "const_item", "use_declaration",
  "static_item", "struct_item", "enum_item", "type_item", "trait_item", "macro_definition", "field_declaration"].map(kind => [
  "id: " + kind, "language: Rust", "severity: hint", "rule:", "  kind: " + kind, "",
].join("\n")).join("---\n");

export function usageMode(file: string, line: number, source: string): "test" | "product" {
  if (/(^|\/)(tests|test_support|fixtures|fixture|test-support)(\/|$)|(?:_test|_tests|_fixture|_fixtures|_test_support)\.rs$|(?:^|\/)test_support\.rs$/.test(file) ||
      /\/(?:supervisor_named_points|supervisor_test_pauses|provider_delivery_submission)\.rs$/.test(file) &&
      file.startsWith(host + "external_provider_supervisor/")) {
    return "test";
  }
  if (!spans.has(file)) {
    const cfgTest = /#\[\s*cfg\s*\(\s*(?:test\s*\)|feature\s*=\s*"(?:test-support|test-observation|runtime-test-support)"|any\(\s*test\s*,\s*feature\s*=\s*"(?:test-support|test-observation|runtime-test-support)")|#\[\s*(?:\w+::)*test(?:\s*\(|\s*\])/;
    const found: [number, number][] = [];
    if (cfgTest.test(source)) {
      const run = spawnSync("ast-grep", ["scan", "--stdin", "--json=compact", "--inline-rules", inlineRules],
        { input: source, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
      if (run.error || (run.status ?? 2) > 1) throw new Error(file + " " + (run.error ?? run.stderr));
      const nodes = JSON.parse(run.stdout || "[]") as Module[];
      const attrs = nodes.filter(n => n.ruleId === "attribute_item");
      const buffer = Buffer.from(source);
      for (const item of nodes.filter(n => n.ruleId !== "attribute_item")) {
        let cursor = item.range.byteOffset.start;
        for (const attr of attrs.filter(a => a.range.byteOffset.end <= cursor).reverse()) {
          const between = buffer.subarray(attr.range.byteOffset.end, cursor).toString()
            .replace(/\/\/[^\n]*/g, "").replace(/\/\*[\s\S]*?\*\//g, "").trim();
          if (between) break;
          if (cfgTest.test(attr.text)) {
            found.push([attr.range.start.line + 1, item.range.end.line + 1]);
            break;
          }
          cursor = attr.range.byteOffset.start;
        }
      }
    }
    spans.set(file, found);
  }
  return spans.get(file)!.some(([from, to]) => from <= line && line <= to) ? "test" : "product";
}

export function classTable(indexedFiles: ReadonlySet<string>) {
  return [
    "| File under Host source | Class | Source of class | Index document |",
    "| --- | --- | --- | --- |",
    ...[...classes].map(([f, c]) => {
      const detail = c.earlierLine ? " [" + c.earlierLine + "](<" + earlier + ":" + c.earlierLine + ">)" :
        c.firstLine ? " · " + c.firstLine.replaceAll("|", "&#124;") : "";
      return "| \x60" + f.slice(host.length) + "\x60 | " + c.kind + " | " + c.reason + detail + " | " +
        (indexedFiles.has(f) ? "yes" : "absent") + " |";
    }),
  ].join("\n");
}
