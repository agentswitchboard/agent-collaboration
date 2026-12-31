/**
 * TypeScript half of the TLS provider drift scanner (pq-cryptography/DEL-03 F8).
 *
 * Tooling builds commands as arrays and runs them through runners, so it is checked by where
 * commands are built and how they can run, not by shell-shaped text:
 * - every `"cargo"` / `"worker-build"` string literal that starts an argv is a call site, and
 *   so is any other spelling of a Rust build executable (`/usr/bin/cargo`, `cargo.exe`,
 *   `cargo-<subcommand>`, `…/worker-build`) that starts an array or is a spawn call's first
 *   argument (Verifier O4); each is classified from its basename and the literals that follow;
 *   outside `runGatedBuild(…)` or `runGatedBuildAsync(…)`, an unclassifiable site fails;
 * - a file holding a compiling site outside either gate may not import
 *   `node:child_process`: it must hand its commands to a `CommandRunner`, whose production
 *   form is `process-command.ts`'s gated `runProcess`;
 * - an `exec`/`execSync` literal shell string is decoded as ECMAScript evaluates it (escapes,
 *   line continuations, template line terminators; Verifier VR1) and lexed like a workflow
 *   script, and every command in it (any list operator or newline, substitutions, a literal
 *   `sh -c` string) that runs a Rust build executable is classified the same way and fails when
 *   it compiles or cannot be classified; `eval`, an unlexable string or a legacy octal or
 *   malformed escape fails closed (Review DR2);
 * - only `process-command.ts` and the gate's own modules may import `ungated-process.ts`;
 * - `process-command.ts` must build `runProcess` with `gatedRunner(runUngatedProcess)`.
 *
 * Not covered: an executable computed at run time (not a literal anywhere on its path to the
 * spawn); the gated `runProcess` checks those it runs, a direct spawn is not checked.
 */
import { unwrapExecutionPrefixes } from "./shell-control-flow.ts";
import { stepEvents } from "./shell-script-events.ts";
import { classifyBuildCommand, isBuildToolName } from "./tls-build-classification.ts";
import { executableName } from "./tls-graph-projection.ts";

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
  /** The string the literal evaluates to, its escapes decoded. */
  readonly value: string;
  readonly start: number;
  readonly end: number;
  /** A legacy octal or malformed `\x` / `\u` escape left `value` unknown (Verifier VR1). */
  readonly undecodable: boolean;
}

const singleCharacterEscapes: Readonly<Record<string, string>> = {
  n: "\n",
  r: "\r",
  t: "\t",
  b: "\b",
  f: "\f",
  v: "\v",
};
/** LF, CR, LINE SEPARATOR and PARAGRAPH SEPARATOR: an escaped one is a line continuation. */
const lineTerminators = new Set([
  "\n",
  "\r",
  String.fromCharCode(0x2028),
  String.fromCharCode(0x2029),
]);

/** The hex digits a sticky `pattern` captures at `from`, or undefined. */
function hexAt(source: string, from: number, pattern: RegExp): string | undefined {
  pattern.lastIndex = from;
  return pattern.exec(source)?.[1];
}

/**
 * Decodes the ECMAScript escape whose backslash is at `at` (Verifier VR1): the text it stands
 * for (`undefined` for a legacy octal or malformed `\x` / `\u` escape) and the offset after it.
 * A line continuation stands for nothing; any other character stands for itself.
 */
function decodeEscape(source: string, at: number): { text: string | undefined; next: number } {
  const escaped = source[at + 1];
  if (escaped === undefined) return { text: undefined, next: at + 1 };
  if (lineTerminators.has(escaped))
    return { text: "", next: at + (escaped === "\r" && source[at + 2] === "\n" ? 3 : 2) };
  const single = singleCharacterEscapes[escaped];
  if (single !== undefined) return { text: single, next: at + 2 };
  if (escaped === "0" && !/[0-9]/.test(source[at + 2] ?? "")) return { text: "\0", next: at + 2 };
  if (/[0-9]/.test(escaped)) return { text: undefined, next: at + 2 };
  if (escaped === "x") {
    const hex = hexAt(source, at + 2, /([0-9A-Fa-f]{2})/y);
    if (hex === undefined) return { text: undefined, next: at + 2 };
    return { text: String.fromCharCode(Number.parseInt(hex, 16)), next: at + 4 };
  }
  if (escaped === "u") {
    const braced = hexAt(source, at + 2, /\{([0-9A-Fa-f]+)\}/y);
    if (braced !== undefined) {
      const codePoint = Number.parseInt(braced, 16);
      const next = at + 4 + braced.length;
      if (codePoint > 0x10ffff) return { text: undefined, next };
      return { text: String.fromCodePoint(codePoint), next };
    }
    const hex = hexAt(source, at + 2, /([0-9A-Fa-f]{4})/y);
    if (hex === undefined) return { text: undefined, next: at + 2 };
    return { text: String.fromCharCode(Number.parseInt(hex, 16)), next: at + 6 };
  }
  const itself = String.fromCodePoint(source.codePointAt(at + 1) ?? 0);
  return { text: itself, next: at + 1 + itself.length };
}

/**
 * The quoted literal opening at `start`: the literal when it is plain (no `${…}`), with the
 * value it evaluates to, and the offset of its closing quote.
 */
function quotedLiteral(
  source: string,
  start: number,
): { literal: Literal | undefined; close: number } {
  const quote = source[start];
  let end = start + 1;
  let value = "";
  let plain = true;
  let undecodable = false;
  while (end < source.length && source[end] !== quote) {
    const character = source[end] ?? "";
    if (character === "\\") {
      const escape = decodeEscape(source, end);
      if (escape.text === undefined) undecodable = true;
      else value += escape.text;
      end = escape.next;
    } else if (quote === "`" && character === "\r") {
      // A template literal's raw CR or CRLF evaluates to LF.
      value += "\n";
      end += source[end + 1] === "\n" ? 2 : 1;
    } else {
      if (quote === "`" && source.slice(end, end + 2) === "${") plain = false;
      value += character;
      end++;
    }
  }
  return { literal: plain ? { value, start, end: end + 1, undecodable } : undefined, close: end };
}

/**
 * Source with comments and string contents blanked, and its plain string literals, each with
 * the value it evaluates to.
 */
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
      const { literal, close } = quotedLiteral(source, index);
      if (literal !== undefined) literals.push(literal);
      code += character + source.slice(index + 1, close).replace(/[^\n]/g, " ") + character;
      index = close + 1;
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

function shellRefusal(where: string, callee: string, what: string): string {
  return `${where}: ${callee} runs ${what}; run it through runGatedBuild(…), runGatedBuildAsync(…) or a CommandRunner`;
}

/** How deep `sh -c '… sh -c …'` strings are followed before failing closed. */
const nestedShellLimit = 3;

/**
 * Every violation in a literal shell string an `exec` / `execSync` runs (Review DR2): each
 * command in it, whatever joins it (`;`, `&&`, `||`, `|`, `&`, newline) and inside `$(…)` or
 * backticks, is classified after its environment assignments and execution prefixes
 * (`command -p`, `env FOO=1`, `nohup`, …; Review DR5), a `command -v` introspection aside; a
 * literal `sh -c` / `bash -c` string is followed; `eval`, a string that cannot be lexed, a prefix
 * that cannot be followed, or nesting past the limit fails closed.
 */
function shellStringViolations(where: string, callee: string, script: string, depth = 0): string[] {
  const refuse = (what: string) => shellRefusal(where, callee, what);
  let events: ReturnType<typeof stepEvents>;
  try {
    // Lexed like a workflow step: one line per newline, backslash continuations joined.
    const lines = script.split(/\r?\n/).map((text, index) => ({ line: index + 1, text }));
    events = stepEvents({ file: where, lines });
  } catch {
    return [refuse("a shell string that cannot be lexed, so its commands cannot be established")];
  }
  const violations: string[] = [];
  for (const event of events) {
    if (event.kind !== "command") continue;
    // Review DR5: `command`, `env`, `nohup` and other prefixes run the words after them.
    const unwrapped = unwrapExecutionPrefixes(event.command.words);
    if (unwrapped.kind === "introspection") continue;
    if (unwrapped.kind === "unprovable") {
      violations.push(
        refuse(`a command behind a prefix that cannot be followed (${unwrapped.reason})`),
      );
      continue;
    }
    const words = unwrapped.words.map((word) => word.replace(/^(["'])(.*)\1$/s, "$2"));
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
  const gated = [...callSpans(code, "runGatedBuild"), ...callSpans(code, "runGatedBuildAsync")];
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
    const where = `${file}:${source.slice(0, spawn.call).split("\n").length}`;
    if (spawn.literal.undecodable)
      violations.push(
        shellRefusal(
          where,
          spawn.callee,
          "a string with a legacy octal or malformed escape, so its commands cannot be established",
        ),
      );
    else violations.push(...shellStringViolations(where, spawn.callee, spawn.literal.value));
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
        `${where}: unclassifiable ${name} call site (${classification.reason}); build it inside runGatedBuild(…) or runGatedBuildAsync(…)`,
      );
      continue;
    }
    if (classification.roles.length > 0 && importsChildProcess)
      violations.push(
        `${where}: ${classification.kind} \`${words.slice(0, 3).join(" ")}\` in a file that spawns processes directly; run it through runGatedBuild(…), runGatedBuildAsync(…) or a CommandRunner`,
      );
  }
  return violations;
}
