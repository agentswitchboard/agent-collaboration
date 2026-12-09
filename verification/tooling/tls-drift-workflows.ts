/**
 * Workflow half of the TLS provider drift scanner (pq-cryptography/DEL-03 R12, F7, F8).
 *
 * Reads every step's `run:` script, finds every `cargo …` / `worker-build …` simple command
 * (including inside `$(…)` substitutions, loops and conditionals) and classifies it
 * (`tls-build-classification.ts`). A compiling command needs, earlier in the same step, a gate
 *   node verification/tooling/assert-tls-provider-graph.ts <role> [--per-package] -- <same words>
 * whose words equal the build's words (environment assignments and redirections aside) and
 * whose role the build accepts. Reported: unclassified commands, missing gates, gates with a
 * different argv, gates after the build, and gates whose failure is ignored (`|| …`, `&`, a
 * pipeline, or `set +e` in the step).
 */
import { classifyBuildCommand, isBuildTool } from "./tls-build-classification.ts";
import { isGraphRole, withoutEnvironment, type GraphRole } from "./tls-graph-projection.ts";

export const gateScript = "verification/tooling/assert-tls-provider-graph.ts";

/** One step's `run:` script with the workflow line each script line came from. */
export interface RunBlock {
  readonly file: string;
  readonly lines: readonly { readonly line: number; readonly text: string }[];
}

/** Every `run:` script in a workflow, one per step. */
export function extractRunBlocks(file: string, workflow: string): RunBlock[] {
  const lines = workflow.split("\n");
  const blocks: RunBlock[] = [];
  for (let index = 0; index < lines.length; index++) {
    const match = /^(\s*)(?:-\s+)?run:\s*(.*)$/.exec(lines[index] ?? "");
    if (match?.[1] === undefined || match[2] === undefined) continue;
    const keyIndent = (lines[index] ?? "").indexOf("run:");
    const value = match[2].trim();
    if (/^[|>][-+]?$/.test(value)) {
      const body: { line: number; text: string }[] = [];
      let indent: number | undefined;
      for (let next = index + 1; next < lines.length; next++) {
        const text = lines[next] ?? "";
        if (text.trim() === "") {
          body.push({ line: next + 1, text: "" });
          continue;
        }
        const leading = text.length - text.trimStart().length;
        if (leading <= keyIndent) break;
        indent ??= leading;
        body.push({ line: next + 1, text: text.slice(Math.min(indent, leading)) });
        index = next;
      }
      blocks.push({ file, lines: body });
    } else {
      const unquoted = /^(["'])(.*)\1$/.exec(value)?.[2] ?? value;
      blocks.push({ file, lines: [{ line: index + 1, text: unquoted }] });
    }
  }
  return blocks;
}

/** A simple shell command: its words and how it is joined to what follows. */
export interface ShellCommand {
  readonly line: number;
  readonly words: readonly string[];
  /** The operator after it (`&&`, `||`, `|`, `;`, `&`), or `end`. */
  readonly next: string;
  readonly negated: boolean;
}

const keywords = new Set([
  "if",
  "then",
  "do",
  "else",
  "elif",
  "while",
  "until",
  "time",
  "exec",
  "{",
  "}",
]);

function substitutionEnd(text: string, open: number): number {
  let depth = 0;
  let quote: string | undefined;
  for (let index = open; index < text.length; index++) {
    const character = text[index];
    if (quote === "'") {
      if (character === "'") quote = undefined;
      continue;
    }
    if (character === "\\") {
      index++;
      continue;
    }
    if (character === "'" && quote === undefined) quote = "'";
    else if (character === '"') quote = quote === '"' ? undefined : '"';
    else if (character === "(") depth++;
    else if (character === ")" && --depth === 0) return index;
  }
  throw new Error(`unterminated $( in: ${text}`);
}

/** Splits one logical shell line into simple commands, substitutions included. */
export function shellCommands(text: string, line: number): ShellCommand[] {
  const commands: ShellCommand[] = [];
  let outer = "";
  for (let index = 0; index < text.length; index++) {
    if (text[index] === "$" && text[index + 1] === "(" && text[index + 2] !== "(") {
      const end = substitutionEnd(text, index + 1);
      commands.push(...shellCommands(text.slice(index + 2, end), line));
      outer += "__SUBSTITUTION__";
      index = end;
    } else outer += text[index];
  }
  const tokens: string[] = [];
  let current = "";
  let quote: string | undefined;
  const flush = () => {
    if (current !== "") tokens.push(current);
    current = "";
  };
  for (let index = 0; index < outer.length; index++) {
    const character = outer[index] ?? "";
    if (quote !== undefined) {
      current += character;
      if (character === "\\" && quote === '"') current += outer[++index] ?? "";
      else if (character === quote) quote = undefined;
      continue;
    }
    if (character === "'" || character === '"') {
      quote = character;
      current += character;
    } else if (character === "#" && current === "") {
      const newline = outer.indexOf("\n", index);
      if (newline === -1) break;
      index = newline - 1;
    } else if (character === "\n") {
      flush();
      tokens.push(";");
    } else if (/\s/.test(character)) flush();
    else if (character === "\\") current += outer[++index] ?? "";
    else if (character === "&" && /^\d*>>?$/.test(current)) current += character;
    else if ("|&;()".includes(character)) {
      flush();
      const pair = outer.slice(index, index + 2);
      if (pair === "&&" || pair === "||") {
        tokens.push(pair);
        index++;
      } else tokens.push(character);
    } else current += character;
  }
  flush();
  let words: string[] = [];
  let negated = false;
  const close = (next: string) => {
    while (words.length > 0 && keywords.has(words[0] ?? "")) words.shift();
    if (words[0] === "!") {
      negated = true;
      words.shift();
    }
    if (words.length > 0) commands.push({ line, words, next, negated });
    words = [];
    negated = false;
  };
  for (let index = 0; index < tokens.length; index++) {
    const token = tokens[index] ?? "";
    if (["&&", "||", "|", ";", "&", "(", ")"].includes(token)) close(token);
    else if (/^\d*>>?&?\d*$|^<$/.test(token)) {
      if (!/&\d+$/.test(token) && !token.endsWith("&")) index++;
    } else if (/^\d*>>?/.test(token) || token.startsWith("<")) {
      // A redirection written together with its target.
    } else words.push(token);
  }
  close("end");
  return commands;
}

/** Whether `text` ends inside a `$(` substitution or a quoted string. */
function isOpen(text: string): boolean {
  let depth = 0;
  let quote: string | undefined;
  for (let index = 0; index < text.length; index++) {
    const character = text[index];
    if (quote === "'") {
      if (character === "'") quote = undefined;
      continue;
    }
    if (character === "\\") index++;
    else if (character === "'" && quote === undefined) quote = "'";
    else if (character === '"') quote = quote === '"' ? undefined : '"';
    else if (character === "#" && quote === undefined && /(^|\s)$/.test(text.slice(0, index)))
      return depth > 0;
    else if (character === "$" && text[index + 1] === "(") {
      depth++;
      index++;
    } else if (character === "(" && depth > 0) depth++;
    else if (character === ")" && depth > 0) depth--;
  }
  return depth > 0 || quote !== undefined;
}

/**
 * Joins backslash continuations and lines inside an open `$(…)` or quote, keeping the first
 * line's number.
 */
export function logicalLines(block: RunBlock): { line: number; text: string }[] {
  const logical: { line: number; text: string }[] = [];
  let pending: { line: number; text: string } | undefined;
  for (const entry of block.lines) {
    const backslash = /\\\s*$/.test(entry.text);
    const text = entry.text.replace(/\\\s*$/, " ");
    pending =
      pending === undefined
        ? { line: entry.line, text }
        : { ...pending, text: `${pending.text}${pending.text.endsWith(" ") ? "" : "\n"}${text}` };
    const continued = backslash || isOpen(pending.text);
    if (!continued) {
      logical.push(pending);
      pending = undefined;
    }
  }
  if (pending !== undefined) logical.push(pending);
  return logical;
}

interface GateCall {
  readonly index: number;
  readonly line: number;
  readonly role: GraphRole | undefined;
  readonly words: readonly string[];
  readonly ignored: boolean;
}

function gateCall(
  command: ShellCommand,
  index: number,
  stepIgnoresErrors: boolean,
): GateCall | undefined {
  const scriptAt = command.words.findIndex(
    (word) => word.replace(/^["']|["']$/g, "") === gateScript,
  );
  if (command.words[0] !== "node" || scriptAt !== 1) return undefined;
  const separator = command.words.indexOf("--");
  const role = command.words[2];
  const flags = command.words.slice(3, separator === -1 ? undefined : separator);
  return {
    index,
    line: command.line,
    role: role !== undefined && isGraphRole(role) ? role : undefined,
    words: separator === -1 ? [] : withoutEnvironment(command.words.slice(separator + 1)),
    ignored:
      stepIgnoresErrors ||
      command.negated ||
      command.next === "||" ||
      command.next === "&" ||
      command.next === "|" ||
      flags.some((flag) => flag !== "--per-package"),
  };
}

/** Every drift violation in one workflow file. */
export function workflowViolations(file: string, workflow: string): string[] {
  const violations: string[] = [];
  for (const block of extractRunBlocks(file, workflow)) {
    const commands = logicalLines(block).flatMap((entry) => shellCommands(entry.text, entry.line));
    const stepIgnoresErrors = commands.some(
      (command) =>
        command.words[0] === "set" && command.words.slice(1).some((word) => /^\+\w*e/.test(word)),
    );
    const gates = commands
      .map((command, index) => gateCall(command, index, stepIgnoresErrors))
      .filter((gate): gate is GateCall => gate !== undefined);
    for (const [index, command] of commands.entries()) {
      if (!isBuildTool(command.words)) continue;
      const words = withoutEnvironment(command.words);
      const classification = classifyBuildCommand(
        words.map((word) => word.replace(/^["']|["']$/g, "")),
      );
      const where = `${file}:${command.line}`;
      if (classification.kind === "unclassified") {
        violations.push(
          `${where}: unclassified invocation (${classification.reason}): ${words.join(" ")}`,
        );
        continue;
      }
      if (classification.roles.length === 0) continue;
      const same = (gate: GateCall) =>
        gate.words.length === words.length && gate.words.every((word, at) => word === words[at]);
      const earlier = gates.filter((gate) => gate.index < index);
      const matching = earlier.filter(same);
      if (matching.length === 0) {
        if (gates.some((gate) => gate.index > index && same(gate)))
          violations.push(`${where}: late gate: the graph gate runs after ${words.join(" ")}`);
        else if (earlier.length > 0)
          violations.push(
            `${where}: mismatched gate: no earlier gate has the argv ${words.join(" ")} (nearest: ${earlier.at(-1)?.words.join(" ")})`,
          );
        else
          violations.push(
            `${where}: missing gate before ${classification.kind} ${words.join(" ")}`,
          );
        continue;
      }
      const usable = matching.filter((gate) => !gate.ignored);
      if (usable.length === 0) {
        violations.push(`${where}: the gate before ${words.join(" ")} has its failure ignored`);
        continue;
      }
      if (
        !usable.some((gate) => gate.role !== undefined && classification.roles.includes(gate.role))
      )
        violations.push(
          `${where}: gate role ${usable.map((gate) => gate.role ?? "(none)").join(", ")} cannot approve ${classification.kind} (needs ${classification.roles.join(" or ")})`,
        );
    }
  }
  return violations;
}
