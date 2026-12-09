/**
 * TypeScript half of the TLS provider drift scanner (pq-cryptography/DEL-03 F8).
 *
 * Tooling builds commands as arrays and runs them through runners, so it is checked by where
 * commands are built and how they can run, not by shell-shaped text:
 * - every `"cargo"` / `"worker-build"` string literal that starts an argv is a call site and is
 *   classified from the literals that follow it; outside a `runGatedBuild(…)` call, an
 *   unclassifiable site fails;
 * - a file holding a compiling site outside `runGatedBuild(…)` may not import
 *   `node:child_process`: it must hand its commands to a `CommandRunner`, whose production
 *   form is `process-command.ts`'s gated `runProcess`;
 * - only `process-command.ts` and the gate's own modules may import `ungated-process.ts`;
 * - `process-command.ts` must build `runProcess` with `gatedRunner(runUngatedProcess)`.
 */
import { classifyBuildCommand } from "./tls-build-classification.ts";

/** Modules allowed to import the raw spawner; all run only read-only `cargo` themselves. */
export const ungatedImporters: readonly string[] = [
  "verification/tooling/process-command.ts",
  "verification/tooling/tls-build-gate.ts",
  "verification/tooling/assert-tls-provider-graph.ts",
  "verification/tooling/tls-build-artifacts.ts",
  "verification/tooling/tls-provider-source-rule.ts",
];

interface Literal {
  readonly value: string;
  readonly start: number;
  readonly end: number;
}

/** Source with comments and string contents blanked, and its plain string literals. */
export function lexTypeScript(source: string): { code: string; literals: Literal[] } {
  let code = "";
  const literals: Literal[] = [];
  let index = 0;
  while (index < source.length) {
    const character = source[index] ?? "";
    const pair = source.slice(index, index + 2);
    if (pair === "//") {
      const end = source.indexOf("\n", index);
      const stop = end === -1 ? source.length : end;
      code += " ".repeat(stop - index);
      index = stop;
    } else if (pair === "/*") {
      const end = source.indexOf("*/", index + 2);
      const stop = end === -1 ? source.length : end + 2;
      code += source.slice(index, stop).replace(/[^\n]/g, " ");
      index = stop;
    } else if (character === '"' || character === "'" || character === "`") {
      let end = index + 1;
      let value = "";
      let plain = true;
      while (end < source.length && source[end] !== character) {
        if (source[end] === "\\") {
          value += source[end + 1] ?? "";
          end += 2;
          continue;
        }
        if (character === "`" && source.slice(end, end + 2) === "${") plain = false;
        value += source[end];
        end++;
      }
      if (plain) literals.push({ value, start: index, end: end + 1 });
      code += character + source.slice(index + 1, end).replace(/[^\n]/g, " ") + character;
      index = end + 1;
    } else {
      code += character;
      index++;
    }
  }
  return { code, literals };
}

function callSpans(code: string, callee: string): [number, number][] {
  const spans: [number, number][] = [];
  const pattern = new RegExp(`\\b${callee}\\s*\\(`, "g");
  for (const match of code.matchAll(pattern)) {
    const open = match.index + match[0].length - 1;
    let depth = 0;
    for (let index = open; index < code.length; index++) {
      if (code[index] === "(") depth++;
      else if (code[index] === ")" && --depth === 0) {
        spans.push([open, index]);
        break;
      }
    }
  }
  return spans;
}

/** The argv words a call-site literal starts, as far as literals spell it out. */
function siteWords(code: string, literals: readonly Literal[], site: number): string[] {
  const first = literals[site];
  if (first === undefined) return [];
  const words = [first.value];
  let depth = 0;
  let previousEnd = first.end;
  let contiguous = true;
  for (let index = site + 1; index < literals.length; index++) {
    const literal = literals[index];
    if (literal === undefined) break;
    const between = code.slice(previousEnd, literal.start);
    for (const character of between) {
      if ("([{".includes(character)) depth++;
      else if (")]}".includes(character)) depth--;
    }
    if (depth < 0) break;
    if (contiguous && !/^[\s,[(]*$/.test(between)) contiguous = false;
    if (!contiguous && words.length < 2) return words;
    words.push(literal.value);
    previousEnd = literal.end;
  }
  return words;
}

/** Every violation in one tooling TypeScript file (repository-relative `file`). */
export function typeScriptViolations(file: string, source: string): string[] {
  const violations: string[] = [];
  const { code, literals } = lexTypeScript(source);
  const gated = callSpans(code, "runGatedBuild");
  const inGateCall = (offset: number) =>
    gated.some(([open, close]) => offset > open && offset < close);
  // An argv bound to a const counts as gated when every use of the const is inside a gate.
  const bindings = [...code.matchAll(/\bconst\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*\[/g)].map(
    (match) => {
      const open = match.index + match[0].length - 1;
      let depth = 0;
      let close = open;
      for (let index = open; index < code.length; index++) {
        if (code[index] === "[") depth++;
        else if (code[index] === "]" && --depth === 0) {
          close = index;
          break;
        }
      }
      return { name: match[1] ?? "", declaration: match.index, open, close };
    },
  );
  const inGate = (offset: number): boolean => {
    if (inGateCall(offset)) return true;
    const binding = bindings.find(({ open, close }) => offset > open && offset < close);
    if (binding === undefined) return false;
    const uses = [...code.matchAll(new RegExp(`\\b${binding.name}\\b`, "g"))]
      .map((match) => match.index)
      .filter((at) => at < binding.declaration || at > binding.close);
    return uses.length > 0 && uses.every(inGateCall);
  };
  const importsChildProcess = literals.some(
    (literal) => literal.value === "node:child_process" || literal.value === "child_process",
  );
  if (
    literals.some((literal) => /(^|\/)ungated-process(\.ts)?$/.test(literal.value)) &&
    !ungatedImporters.includes(file)
  )
    violations.push(`${file}: imports ungated-process.ts; run commands through process-command.ts`);
  if (
    file === "verification/tooling/process-command.ts" &&
    !/export const runProcess: CommandRunner = gatedRunner\(runUngatedProcess\);/.test(source)
  )
    violations.push(`${file}: runProcess no longer passes through gatedRunner(runUngatedProcess)`);
  for (const [index, literal] of literals.entries()) {
    if (literal.value !== "cargo" && literal.value !== "worker-build") continue;
    // An argv starts after `[`, `(` or `,`; a comparison such as `name === "cargo"` does not.
    const before = code.slice(Math.max(0, literal.start - 400), literal.start).trimEnd();
    const last = before.at(-1);
    if (last === undefined || !"[(,".includes(last)) continue;
    const line = source.slice(0, literal.start).split("\n").length;
    if (inGate(literal.start)) continue;
    const words = siteWords(code, literals, index);
    const classification = classifyBuildCommand(words);
    const where = `${file}:${line}`;
    if (classification.kind === "unclassified" || (words.length < 2 && literal.value === "cargo")) {
      violations.push(
        `${where}: unclassifiable ${literal.value} call site (${classification.reason}); build it inside runGatedBuild(…)`,
      );
      continue;
    }
    if (classification.roles.length > 0 && importsChildProcess)
      violations.push(
        `${where}: ${classification.kind} \`${words.slice(0, 3).join(" ")}\` in a file that spawns processes directly; run it through runGatedBuild(…) or a CommandRunner`,
      );
  }
  return violations;
}
