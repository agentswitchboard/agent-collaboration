/**
 * TypeScript half of the TLS provider drift scanner (pq-cryptography/DEL-03 F8).
 *
 * Tooling builds commands as arrays and runs them through runners, so it is checked by where
 * commands are built and how they can run, not by shell-shaped text:
 * - every `"cargo"` / `"worker-build"` string literal that starts an argv is a call site, and
 *   so is any other spelling of a Rust build executable (`/usr/bin/cargo`, `cargo.exe`,
 *   `cargo-<subcommand>`, `…/worker-build`) that starts an array or is a spawn call's first
 *   argument (Verifier O4); each is classified from its basename and the literals that follow;
 *   outside a `runGatedBuild(…)` call, an unclassifiable site fails;
 * - a file holding a compiling site outside `runGatedBuild(…)` may not import
 *   `node:child_process`: it must hand its commands to a `CommandRunner`, whose production
 *   form is `process-command.ts`'s gated `runProcess`;
 * - an `exec`/`execSync` literal shell string is lexed like a workflow script, and every command
 *   in it (any list operator, substitutions, a literal `sh -c` string) that runs a Rust build
 *   executable is classified the same way and fails when it compiles or cannot be classified;
 *   `eval` or an unlexable string fails closed (Review DR2);
 * - only `process-command.ts` and the gate's own modules may import `ungated-process.ts`;
 * - `process-command.ts` must build `runProcess` with `gatedRunner(runUngatedProcess)`.
 *
 * Not covered: an executable computed at run time (not a literal anywhere on its path to the
 * spawn); the gated `runProcess` checks those it runs, a direct spawn is not checked.
 */
import { shellEvents } from "./shell-script-events.ts";
import { classifyBuildCommand, isBuildToolName } from "./tls-build-classification.ts";
import { executableName, withoutEnvironment } from "./tls-graph-projection.ts";

const spawnFunctions = new Set([
  "spawn",
  "spawnSync",
  "execFile",
  "execFileSync",
  "exec",
  "execSync",
]);
const shellStringFunctions = new Set(["exec", "execSync"]);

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

const shells = new Set(["sh", "bash", "zsh", "dash", "ksh"]);
/** How deep `sh -c '… sh -c …'` strings are followed before failing closed. */
const nestedShellLimit = 3;

/**
 * Every violation in a literal shell string an `exec` / `execSync` runs (Review DR2): each
 * command in it, whatever joins it (`;`, `&&`, `||`, `|`, `&`, newline) and inside `$(…)` or
 * backticks, is classified after its environment assignments; a literal `sh -c` / `bash -c`
 * string is followed; `eval`, a string that cannot be lexed, or nesting past the limit fails
 * closed.
 */
function shellStringViolations(where: string, callee: string, script: string, depth = 0): string[] {
  const refuse = (what: string) =>
    `${where}: ${callee} runs ${what}; run it through runGatedBuild(…) or a CommandRunner`;
  let events: ReturnType<typeof shellEvents>;
  try {
    events = shellEvents(script, 1);
  } catch {
    return [refuse("a shell string that cannot be lexed, so its commands cannot be established")];
  }
  const violations: string[] = [];
  for (const event of events) {
    if (event.kind !== "command") continue;
    const words = withoutEnvironment(event.command.words).map((word) =>
      word.replace(/^(["'])(.*)\1$/s, "$2"),
    );
    const name = executableName(words[0]);
    if (name === "eval") {
      violations.push(refuse("eval through a shell, which cannot be shown free of builds"));
      continue;
    }
    if (shells.has(name)) {
      const flag = words.findIndex((word) => /^-[A-Za-z]*c[A-Za-z]*$/.test(word));
      const nested = flag === -1 ? undefined : words[flag + 1];
      if (flag === -1) continue;
      if (nested === undefined || depth + 1 > nestedShellLimit)
        violations.push(refuse(`a nested ${name} -c string that cannot be followed`));
      else violations.push(...shellStringViolations(where, callee, nested, depth + 1));
      continue;
    }
    if (!isBuildToolName(name)) continue;
    const command = [name, ...words.slice(1)];
    const classification = classifyBuildCommand(command);
    if (classification.kind === "unclassified" || classification.roles.length > 0)
      violations.push(
        refuse(`${classification.kind} \`${command.slice(0, 3).join(" ")}\` through a shell`),
      );
  }
  return violations;
}

interface DirectSpawn {
  /** The imported function's own name (`spawnSync`, …). */
  readonly callee: string;
  /** Offset of the call's `(`. */
  readonly call: number;
  /** The first argument, when it is a whole string literal. */
  readonly literal: Literal | undefined;
}

/**
 * Every call of a `node:child_process` spawn function, through a named, aliased, default or
 * namespace import.
 */
function directSpawns(source: string, code: string, literals: readonly Literal[]): DirectSpawn[] {
  const callees = new Map<string, string>();
  const namespaces: string[] = [];
  const imports =
    /import\s+(?:\*\s+as\s+([\w$]+)|([\w$]+)\s*(?:,\s*\{([^}]*)\})?|\{([^}]*)\})\s+from\s+["'](?:node:)?child_process["']/g;
  for (const match of source.matchAll(imports)) {
    for (const namespace of [match[1], match[2]])
      if (namespace !== undefined) namespaces.push(namespace);
    for (const specifier of `${match[3] ?? ""},${match[4] ?? ""}`.split(",")) {
      const [imported = "", local = imported] = specifier.trim().split(/\s+as\s+/);
      if (spawnFunctions.has(imported)) callees.set(local, imported);
    }
  }
  const spawns: DirectSpawn[] = [];
  const firstArgument = (open: number): Literal | undefined => {
    const start = open + 1 + (/^\s*/.exec(code.slice(open + 1))?.[0].length ?? 0);
    const literal = literals.find((candidate) => candidate.start === start);
    if (literal === undefined) return undefined;
    return /^\s*[,)]/.test(code.slice(literal.end)) ? literal : undefined;
  };
  for (const [local, imported] of callees)
    for (const match of code.matchAll(
      new RegExp(`(?<![.\\w$])${local.replace("$", "\\$")}\\s*\\(`, "g"),
    )) {
      const open = match.index + match[0].length - 1;
      spawns.push({ callee: imported, call: open, literal: firstArgument(open) });
    }
  for (const namespace of namespaces)
    for (const match of code.matchAll(
      new RegExp(`(?<![.\\w$])${namespace.replace("$", "\\$")}\\s*\\.\\s*(\\w+)\\s*\\(`, "g"),
    )) {
      const imported = match[1] ?? "";
      if (!spawnFunctions.has(imported)) continue;
      const open = match.index + match[0].length - 1;
      spawns.push({ callee: imported, call: open, literal: firstArgument(open) });
    }
  return spawns;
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
  const spawns = directSpawns(source, code, literals).filter(({ call }) => !inGateCall(call));
  const spawnFirstArguments = new Set(
    spawns.flatMap(({ literal }) => (literal === undefined ? [] : [literal.start])),
  );
  for (const spawn of spawns) {
    if (spawn.literal === undefined || !shellStringFunctions.has(spawn.callee)) continue;
    const line = source.slice(0, spawn.call).split("\n").length;
    violations.push(...shellStringViolations(`${file}:${line}`, spawn.callee, spawn.literal.value));
  }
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
    const name = executableName(literal.value);
    if (!isBuildToolName(name)) continue;
    // An argv starts after `[`, `(` or `,`; a comparison such as `name === "cargo"` does not.
    // A path, `.exe` or `cargo-<subcommand>` spelling counts only where it starts an array or
    // a spawn call, so a path handed to `join(…)` is not an argv.
    const before = code.slice(Math.max(0, literal.start - 400), literal.start).trimEnd();
    const last = before.at(-1);
    if (last === undefined || !"[(,".includes(last)) continue;
    const plain = literal.value === "cargo" || literal.value === "worker-build";
    if (!plain && last !== "[" && !spawnFirstArguments.has(literal.start)) continue;
    const line = source.slice(0, literal.start).split("\n").length;
    if (inGate(literal.start)) continue;
    const words = [name, ...siteWords(code, literals, index).slice(1)];
    const classification = classifyBuildCommand(words);
    const where = `${file}:${line}`;
    if (classification.kind === "unclassified" || (words.length < 2 && name === "cargo")) {
      violations.push(
        `${where}: unclassifiable ${name} call site (${classification.reason}); build it inside runGatedBuild(…)`,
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
