/**
 * Gives a step's shell event stream its control-flow structure (pq-cryptography/DEL-03 F8,
 * Verifier O1, O2): which block each command runs in, which `&&` list it belongs to, the loop
 * ranges a value can travel around, and which shell variables each command can change.
 *
 * A block is one `if`/`elif`/`else` branch, a condition list, a loop body, a `case`, a brace
 * group, a subshell or a function body. A command runs whenever every block on its path is
 * entered, so a gate dominates a build only from the same block or an enclosing one.
 */
import type { ReservedWord, ShellCommand, ShellEvent } from "./shell-script-events.ts";

export type BlockKind =
  | "condition"
  | "branch"
  | "loop"
  | "case"
  | "brace"
  | "subshell"
  | "function";

export interface Block {
  readonly id: number;
  readonly kind: BlockKind;
  /** First command index the block (or, for a loop, its header and condition) covers. */
  readonly start: number;
  /** Command index just past the block; set when it closes. */
  end: number;
}

/** A command with where it runs. */
export interface ScopedCommand extends ShellCommand {
  readonly index: number;
  /** Ids of the blocks enclosing it, outermost first. */
  readonly path: readonly number[];
  /** Commands joined by `&&` share a chain. */
  readonly chain: number;
}

export type ControlFlow =
  | {
      readonly kind: "followed";
      readonly commands: readonly ScopedCommand[];
      readonly blocks: ReadonlyMap<number, Block>;
    }
  | { readonly kind: "unfollowable"; readonly line: number; readonly reason: string };

interface OpenBlock {
  readonly block: Block;
  /** For a `while`/`until` condition: it becomes the loop body's start. */
  readonly loopCondition: boolean;
}

/** The script line an event came from. */
function eventLine(event: ShellEvent): number {
  return event.kind === "command" ? event.command.line : event.line;
}

/** Walks events in order, keeping the open blocks; one walker per step. */
class ControlFlowWalker {
  readonly commands: ScopedCommand[] = [];
  readonly blocks = new Map<number, Block>();
  readonly stack: OpenBlock[] = [];
  private chain = 0;
  private pendingLoopStart: number | undefined;
  private pendingFunction = false;

  private open(kind: BlockKind, loopCondition = false, start = this.commands.length): void {
    const block: Block = { id: this.blocks.size + 1, kind, start, end: -1 };
    this.blocks.set(block.id, block);
    this.stack.push({ block, loopCondition });
  }

  private closeTop(kinds: readonly BlockKind[]): OpenBlock | undefined {
    const top = this.stack.at(-1);
    if (top === undefined || !kinds.includes(top.block.kind)) return undefined;
    this.stack.pop();
    top.block.end = this.commands.length;
    return top;
  }

  record(command: ShellCommand): void {
    if (command.inSubstitution || command.previous !== "&&") this.chain++;
    this.commands.push({
      ...command,
      index: this.commands.length,
      path: this.stack.map(({ block }) => block.id),
      chain: this.chain,
    });
  }

  /** Applies a reserved word; returns why it does not fit, if it does not. */
  reserved(word: ReservedWord): string | undefined {
    switch (word) {
      case "if":
        this.open("condition");
        return undefined;
      case "while":
      case "until":
        this.open("condition", true);
        return undefined;
      case "then":
        if (this.stack.at(-1)?.loopCondition !== false || !this.closeTop(["condition"]))
          return "then without if";
        this.open("branch");
        return undefined;
      case "elif":
      case "else":
        if (this.closeTop(["branch"]) === undefined) return `${word} outside an if`;
        this.open(word === "elif" ? "condition" : "branch");
        return undefined;
      case "fi":
        return this.closeTop(["branch"]) === undefined ? "fi without if" : undefined;
      case "do":
        return this.openLoopBody();
      case "done":
        return this.closeTop(["loop"]) === undefined ? "done without do" : undefined;
      case "esac":
        return this.closeTop(["case"]) === undefined ? "esac without case" : undefined;
      case "{":
        this.open(this.pendingFunction ? "function" : "brace");
        this.pendingFunction = false;
        return undefined;
      case "}":
        return this.closeTop(["brace", "function"]) === undefined ? "} without {" : undefined;
    }
  }

  private openLoopBody(): string | undefined {
    const condition =
      this.stack.at(-1)?.loopCondition === true ? this.closeTop(["condition"]) : undefined;
    const start = condition?.block.start ?? this.pendingLoopStart;
    if (start === undefined) return "do without a loop header";
    this.pendingLoopStart = undefined;
    this.open("loop", false, start);
    return undefined;
  }

  /** Applies any non-command event; returns why it does not fit, if it does not. */
  structural(event: Exclude<ShellEvent, { kind: "command" }>): string | undefined {
    const inCase = this.stack.at(-1)?.block.kind === "case";
    switch (event.kind) {
      case "reserved":
        return this.reserved(event.word);
      case "loop-header":
        // The header assigns the loop variable before every iteration.
        this.pendingLoopStart = this.commands.length;
        this.record({
          line: event.line,
          words: ["for", event.variable],
          previous: ";",
          next: ";",
          negated: false,
          inSubstitution: false,
        });
        return undefined;
      case "case-header":
        this.open("case");
        return undefined;
      case "function-definition":
        this.pendingFunction = true;
        return undefined;
      case "subshell-open":
        if (inCase) return undefined;
        this.open(this.pendingFunction ? "function" : "subshell");
        this.pendingFunction = false;
        return undefined;
      case "close-parenthesis":
        if (inCase) return undefined;
        return this.closeTop(["subshell", "function"]) === undefined ? ") without (" : undefined;
    }
  }
}

/** Walks `events` into blocks; any structure it cannot match is reported, never guessed. */
export function followControlFlow(events: readonly ShellEvent[]): ControlFlow {
  const walker = new ControlFlowWalker();
  for (const event of events) {
    if (event.kind === "command") {
      walker.record(event.command);
      continue;
    }
    const problem = walker.structural(event);
    if (problem !== undefined)
      return { kind: "unfollowable", line: eventLine(event), reason: problem };
  }
  const unclosed = walker.stack.at(-1);
  if (unclosed !== undefined)
    return {
      kind: "unfollowable",
      line: walker.commands.at(-1)?.line ?? 0,
      reason: `unclosed ${unclosed.block.kind}`,
    };
  return { kind: "followed", commands: walker.commands, blocks: walker.blocks };
}

/** Stands for every variable: the command can change any of them. */
export const anyVariable = "*";
/** Stands for the positional parameters `$1…`, `$@`, `$*`, `$#`. */
export const positionalParameters = "@";
/** Variables bash changes by itself between any two commands. */
const volatileVariables = new Set([
  "RANDOM",
  "SRANDOM",
  "SECONDS",
  "BASHPID",
  "LINENO",
  "!",
  "?",
  "$",
  "EPOCHREALTIME",
  "EPOCHSECONDS",
]);

/** The variables `words` expand; positional parameters as `@`. */
export function referencedVariables(words: readonly string[]): Set<string> {
  const names = new Set<string>();
  for (const word of words)
    for (const match of word.matchAll(/\$\{?(#)?([A-Za-z_][A-Za-z0-9_]*|[0-9@*#?!$])/g)) {
      const name = match[2] ?? "";
      names.add(/^[0-9@*#]$/.test(name) ? positionalParameters : name);
    }
  return names;
}

/** Whether any of `names` changes by itself between commands. */
export function referencesVolatile(names: ReadonlySet<string>): boolean {
  return [...names].some((name) => volatileVariables.has(name));
}

const assignment = /^([A-Za-z_][A-Za-z0-9_]*)(\[[^\]]*\])?\+?=/;
const declaringBuiltins = new Set(["export", "declare", "local", "typeset", "readonly"]);
const nameListBuiltins = new Set(["unset", "read", "mapfile", "readarray"]);
const opaqueBuiltins = new Set(["eval", "source", "."]);

/** The variables `command` can change in the running shell; `*` when it could be any. */
export function mutatedVariables(command: ShellCommand): Set<string> {
  const names = new Set<string>();
  const words = command.words.map((word) => word.replace(/^["']|["']$/g, ""));
  let index = 0;
  for (; index < words.length; index++) {
    const name = assignment.exec(words[index] ?? "")?.[1];
    if (name === undefined) break;
    names.add(name);
  }
  const builtin = words[index] ?? "";
  const operands = words.slice(index + 1).filter((word) => !word.startsWith("-"));
  const plainName = (word: string) => /^([A-Za-z_][A-Za-z0-9_]*)/.exec(word)?.[1];
  if (builtin === "for") names.add(words[index + 1] ?? anyVariable);
  else if (declaringBuiltins.has(builtin) || nameListBuiltins.has(builtin))
    for (const operand of operands) {
      const name = plainName(operand);
      if (name !== undefined) names.add(name);
    }
  else if (builtin === "printf") {
    const target = words.indexOf("-v");
    if (target !== -1) names.add(words[target + 1] ?? anyVariable);
  } else if (builtin === "getopts") names.add(words[index + 2] ?? anyVariable);
  else if (builtin === "shift" || (builtin === "set" && operands.length > 0))
    names.add(positionalParameters);
  else if (opaqueBuiltins.has(builtin)) names.add(anyVariable);
  return names;
}
