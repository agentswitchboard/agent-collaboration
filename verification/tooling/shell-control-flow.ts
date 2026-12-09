/**
 * Gives a step's shell event stream its control-flow structure (pq-cryptography/DEL-03 F8,
 * Verifier O1, O2, RC1, RC2): which block each command runs in, which `&&` list it belongs to,
 * the loop ranges a value can travel around, where `errexit` is suppressed, and which shell
 * variables each command reads or can change.
 *
 * A block is an `if` compound (its condition lists and branches inside it), one condition list,
 * one branch, a loop body, a `case`, a brace group, a subshell or a function body. A command
 * runs whenever every block on its path is entered, so a gate dominates a build only from the
 * same block or an enclosing one.
 */
import {
  arithmeticCommandPattern,
  arithmeticExpansionPattern,
  decodeExpression,
  type ReservedWord,
  type ShellCommand,
  type ShellEvent,
} from "./shell-script-events.ts";

export type BlockKind =
  | "if"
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
  /** The function's name, for a function body. */
  readonly name: string | undefined;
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
      /**
       * Compound blocks whose failure is ignored, so `errexit` is off inside them: opened after
       * `!`, or followed by `||` / `&&` once closed.
       */
      readonly suppressed: ReadonlySet<number>;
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
  readonly suppressed = new Set<number>();
  private chain = 0;
  private pendingLoopStart: number | undefined;
  private pendingNegatedLoop = false;
  private pendingFunction: string | undefined;
  /** The block that closed last, until a command or an opening follows it. */
  private lastClosed: Block | undefined;

  private open(
    kind: BlockKind,
    options: { loopCondition?: boolean; start?: number; negated?: boolean; name?: string } = {},
  ): void {
    const block: Block = {
      id: this.blocks.size + 1,
      kind,
      name: options.name,
      start: options.start ?? this.commands.length,
      end: -1,
    };
    this.blocks.set(block.id, block);
    this.stack.push({ block, loopCondition: options.loopCondition ?? false });
    if (options.negated === true) this.suppressed.add(block.id);
    this.lastClosed = undefined;
  }

  private closeTop(kinds: readonly BlockKind[]): OpenBlock | undefined {
    const top = this.stack.at(-1);
    if (top === undefined || !kinds.includes(top.block.kind)) return undefined;
    this.stack.pop();
    top.block.end = this.commands.length;
    this.lastClosed = top.block;
    return top;
  }

  record(command: ShellCommand): void {
    if (!command.inSubstitution) {
      // `} || …`, `fi && …`, `) || …`: the compound's failure no longer stops the step.
      if (this.lastClosed !== undefined && (command.previous === "||" || command.previous === "&&"))
        this.suppressed.add(this.lastClosed.id);
      this.lastClosed = undefined;
    }
    if (command.inSubstitution || command.previous !== "&&") this.chain++;
    this.commands.push({
      ...command,
      index: this.commands.length,
      path: this.stack.map(({ block }) => block.id),
      chain: this.chain,
    });
  }

  /** Applies a reserved word; returns why it does not fit, if it does not. */
  reserved(word: ReservedWord, negated: boolean): string | undefined {
    switch (word) {
      case "if":
        this.open("if", { negated });
        this.open("condition");
        return undefined;
      case "while":
      case "until":
        this.pendingNegatedLoop = negated;
        this.open("condition", { loopCondition: true });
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
        if (this.closeTop(["branch"]) === undefined) return "fi without if";
        return this.closeTop(["if"]) === undefined ? "fi without if" : undefined;
      case "do":
        return this.openLoopBody();
      case "done":
        return this.closeTop(["loop"]) === undefined ? "done without do" : undefined;
      case "esac":
        return this.closeTop(["case"]) === undefined ? "esac without case" : undefined;
      case "{":
        this.openGroup("brace", negated);
        return undefined;
      case "}":
        return this.closeTop(["brace", "function"]) === undefined ? "} without {" : undefined;
    }
  }

  /** A brace group or subshell, or the function body a definition is waiting for. */
  private openGroup(kind: "brace" | "subshell", negated: boolean): void {
    const name = this.pendingFunction;
    this.pendingFunction = undefined;
    if (name === undefined) this.open(kind, { negated });
    else this.open("function", { name, negated });
  }

  private openLoopBody(): string | undefined {
    const condition =
      this.stack.at(-1)?.loopCondition === true ? this.closeTop(["condition"]) : undefined;
    const start = condition?.block.start ?? this.pendingLoopStart;
    if (start === undefined) return "do without a loop header";
    this.pendingLoopStart = undefined;
    this.open("loop", { start, negated: this.pendingNegatedLoop });
    this.pendingNegatedLoop = false;
    return undefined;
  }

  /** Applies any non-command event; returns why it does not fit, if it does not. */
  structural(event: Exclude<ShellEvent, { kind: "command" }>): string | undefined {
    const inCase = this.stack.at(-1)?.block.kind === "case";
    switch (event.kind) {
      case "reserved":
        return this.reserved(event.word, event.negated);
      case "loop-header":
        // The header assigns the loop variable before every iteration.
        this.pendingLoopStart = this.commands.length;
        this.pendingNegatedLoop = event.negated;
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
        this.open("case", { negated: event.negated });
        return undefined;
      case "function-definition":
        this.pendingFunction = event.name;
        return undefined;
      case "subshell-open":
        if (inCase) return undefined;
        this.openGroup("subshell", event.negated);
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
  return {
    kind: "followed",
    commands: walker.commands,
    blocks: walker.blocks,
    suppressed: walker.suppressed,
  };
}

const assignment = /^([A-Za-z_][A-Za-z0-9_]*)(\[[^\]]*\])?\+?=/;

function unquoted(word: string | undefined): string {
  return (word ?? "").replace(/^["']|["']$/g, "");
}

/**
 * What a simple command runs once its execution prefixes are removed (Review DR4, DR5): the
 * wrapped command's words; a `command -v` / `-V` that only describes a command; or a prefix
 * whose options cannot be followed, which fails closed.
 */
export type UnwrappedCommand =
  | { readonly kind: "command"; readonly words: readonly string[] }
  | { readonly kind: "introspection" }
  | { readonly kind: "unprovable"; readonly reason: string };

/** The options one execution prefix accepts before the command it runs. */
interface ExecutionPrefix {
  /** Options that take no value. */
  readonly flags: RegExp;
  /** Options whose value is the next word. */
  readonly valued: RegExp;
  /** `NAME=VALUE` words among and after the options set the command's environment (`env`). */
  readonly assignments: boolean;
  /** An option cluster that describes the command instead of running it (`command -v`). */
  readonly introspection?: RegExp;
}

const noOption = /(?!)/;
const executionPrefixes: ReadonlyMap<string, ExecutionPrefix> = new Map([
  [
    "command",
    {
      flags: /^-p+$/,
      valued: noOption,
      assignments: false,
      introspection: /^-[pvV]*[vV][pvV]*$/,
    },
  ],
  ["builtin", { flags: noOption, valued: noOption, assignments: false }],
  [
    "env",
    {
      flags: /^(?:-[i0v]+|--ignore-environment|--null|--verbose|--unset=.+|--chdir=.+)$/,
      valued: /^-[uC]$/,
      assignments: true,
    },
  ],
  ["exec", { flags: /^-[cl]+$/, valued: /^-a$/, assignments: false }],
  ["time", { flags: /^-p$/, valued: noOption, assignments: false }],
  ["nohup", { flags: noOption, valued: noOption, assignments: false }],
  ["nice", { flags: /^(?:-\d+|-n-?\d+|--adjustment=-?\d+)$/, valued: /^-n$/, assignments: false }],
]);
/**
 * The lexer (`shell-script-events.ts`) drops a command's leading `exec` or `time` word but not
 * its options, so a command that starts with an option word is read with their options.
 */
const strippedExecOrTime: ExecutionPrefix = {
  flags: /^-(?:[cl]+|p)$/,
  valued: /^-a$/,
  assignments: false,
};

/**
 * Removes leading `NAME=VALUE` assignments and every stacked execution prefix (`command`,
 * `builtin`, `env`, `exec`, `time`, `nohup`, `nice`) with the options each supports, so
 * `command -p -- builtin -- cd ../b` runs `cd ../b` (Review DR4, DR5). An unsupported option
 * makes the command unprovable. Words are inspected unquoted; the returned words keep their
 * quotes.
 */
export function unwrapExecutionPrefixes(words: readonly string[]): UnwrappedCommand {
  let index = 0;
  const skipAssignments = () => {
    while (index < words.length && assignment.test(unquoted(words[index]))) index++;
  };
  skipAssignments();
  const startsWithOption = unquoted(words[index]).startsWith("-");
  for (let first = true; ; first = false) {
    const named = unquoted(words[index]).split("/").at(-1) ?? "";
    const stripped = first && startsWithOption;
    const prefix = stripped ? strippedExecOrTime : executionPrefixes.get(named);
    const name = stripped ? "exec or time" : named;
    if (prefix === undefined) return { kind: "command", words: words.slice(index) };
    if (!stripped) index++;
    for (;;) {
      const word = unquoted(words[index]);
      if (word === "--") {
        index++;
        break;
      }
      if (prefix.assignments && assignment.test(word)) index++;
      else if (!word.startsWith("-")) break;
      else if (prefix.introspection?.test(word) === true) return { kind: "introspection" };
      else if (prefix.flags.test(word)) index++;
      else if (prefix.valued.test(word) && index + 1 < words.length) index += 2;
      else return { kind: "unprovable", reason: `unsupported ${name} option ${word}` };
    }
    if (prefix.assignments) skipAssignments();
  }
}

/**
 * The command a simple command runs, past assignments and execution prefixes: empty for a
 * `command -v` introspection, the prefix itself when its options cannot be followed.
 */
export function invokedName(command: ShellCommand): string {
  const unwrapped = unwrapExecutionPrefixes(command.words);
  if (unwrapped.kind === "introspection") return "";
  if (unwrapped.kind === "unprovable")
    return unquoted(command.words.find((word) => !assignment.test(unquoted(word))));
  return unquoted(unwrapped.words[0]);
}

/**
 * Function names whose body runs with `errexit` suppressed (Verifier RC2). A call suppresses it
 * when it is a condition, negated, or followed by `||` / `&&`, or sits in a suppressed compound
 * block; whatever a suppressed function calls is suppressed too. A dynamic or `eval` call in a
 * suppressed place could be any function, so it suppresses them all.
 */
export function errexitSuppressedFunctions(
  flow: Extract<ControlFlow, { kind: "followed" }>,
): Set<string> {
  const defined = new Set<string>();
  for (const block of flow.blocks.values())
    if (block.kind === "function" && block.name !== undefined) defined.add(block.name);
  const suppressed = new Set<string>();
  const visit = (command: ScopedCommand): void => {
    const name = invokedName(command);
    if (/^(eval|source|\.)$/.test(name) || name.includes("$") || name.includes("__SUBSTITUTION_"))
      for (const each of defined) suppressed.add(each);
    else if (defined.has(name)) suppressed.add(name);
  };
  for (const command of flow.commands) {
    const inSuppressedPlace = command.path.some(
      (id) => flow.blocks.get(id)?.kind === "condition" || flow.suppressed.has(id),
    );
    if (inSuppressedPlace || command.negated || command.next === "||" || command.next === "&&")
      visit(command);
  }
  for (let size = -1; size !== suppressed.size;) {
    size = suppressed.size;
    for (const command of flow.commands)
      if (
        command.path.some((id) => {
          const block = flow.blocks.get(id);
          return block?.kind === "function" && suppressed.has(block.name ?? "");
        })
      )
        visit(command);
  }
  return suppressed;
}

/** Whether the command it runs is named by an expansion, so it could be any command. */
export function invokesDynamically(command: ShellCommand): boolean {
  const name = invokedName(command);
  return name.includes("$") || name.includes("__SUBSTITUTION_");
}

/** Builtins that change the shell's working directory, or run text that can. */
const directoryChangers = new Set(["cd", "pushd", "popd", "eval", "source", "."]);

/**
 * Whether `command` itself can change the running shell's working directory (Review DR1, DR4),
 * through any execution prefix. A prefix that cannot be followed counts as a change.
 */
export function changesWorkingDirectory(command: ShellCommand): boolean {
  const unwrapped = unwrapExecutionPrefixes(command.words);
  if (unwrapped.kind === "unprovable") return true;
  return unwrapped.kind === "command" && directoryChangers.has(unquoted(unwrapped.words[0]));
}

/**
 * Functions whose call can change the caller's working directory (Review DR1): their body runs
 * a directory change, a call to another such function, or a dynamic call. A command inside a
 * subshell or substitution within the body changes only that child, so it does not count.
 */
export function directoryChangingFunctions(
  flow: Extract<ControlFlow, { kind: "followed" }>,
): Set<string> {
  const changers = new Set<string>();
  for (let size = -1; size !== changers.size;) {
    size = changers.size;
    for (const command of flow.commands) {
      const at = command.path.findLastIndex((id) => flow.blocks.get(id)?.kind === "function");
      const body = flow.blocks.get(command.path[at] ?? -1);
      if (body?.name === undefined || command.inSubstitution) continue;
      if (command.path.slice(at + 1).some((id) => flow.blocks.get(id)?.kind === "subshell"))
        continue;
      if (
        changesWorkingDirectory(command) ||
        changers.has(invokedName(command)) ||
        invokesDynamically(command)
      )
        changers.add(body.name);
    }
  }
  return changers;
}

/** Stands for every variable: the command can change any of them. */
export const anyVariable = "*";
/** Stands for the positional parameters `$1…`, `$@`, `$*`, `$#`. */
export const positionalParameters = "@";
/**
 * Stands for an expansion whose inputs cannot be listed or which assigns while it expands:
 * `${!ref}`, `${x:=v}`, `$((i++))`, or an unclosed `${`.
 */
export const unboundedReference = "<unbounded>";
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

/**
 * Bash's whole set of arithmetic operators that change a variable (Verifier RC3): `=`, the ten
 * compound assignments `+= -= *= /= %= <<= >>= &= ^= |=`, and `++` / `--`. The comparisons
 * `== != <= >=` and the plain shifts `<< >>` do not match.
 */
const arithmeticSideEffect = /<<=|>>=|[+\-*/%&^|]=|(?<![=!<>])=(?!=)|\+\+|--/;

/** Every variable an arithmetic expression reads; unbounded if it assigns. */
function addArithmetic(expression: string, names: Set<string>): void {
  if (arithmeticSideEffect.test(expression)) names.add(unboundedReference);
  for (const match of expression.matchAll(/[A-Za-z_][A-Za-z0-9_]*/g)) names.add(match[0]);
  addExpansions(expression, names);
}

/** The index of the bracket closing the one at `open`, or -1. */
function closingIndex(text: string, open: number, opening: string, closing: string): number {
  let depth = 0;
  for (let index = open; index < text.length; index++) {
    if (text[index] === opening) depth++;
    else if (text[index] === closing && --depth === 0) return index;
  }
  return -1;
}

/** The variables one `${…}` body reads: its parameter, subscript, slice and nested expansions. */
function addBraceExpansion(body: string, names: Set<string>): void {
  if (body.startsWith("!")) {
    names.add(body === "!" ? "!" : unboundedReference);
    return;
  }
  const rest = body.length > 1 && body.startsWith("#") ? body.slice(1) : body;
  const parameter = /^([A-Za-z_][A-Za-z0-9_]*|[0-9]+|[@*#?$!-])/.exec(rest)?.[1];
  if (parameter === undefined) {
    names.add(unboundedReference);
    return;
  }
  names.add(/^([0-9]+|[@*#])$/.test(parameter) ? positionalParameters : parameter);
  let operation = rest.slice(parameter.length);
  if (operation.startsWith("[")) {
    const close = closingIndex(operation, 0, "[", "]");
    if (close === -1) {
      names.add(unboundedReference);
      return;
    }
    const subscript = operation.slice(1, close);
    if (subscript !== "@" && subscript !== "*") addArithmetic(subscript, names);
    operation = operation.slice(close + 1);
  }
  if (operation === "") return;
  if (/^:?=/.test(operation)) names.add(unboundedReference);
  else if (/^:([^-=?+]|$)/.test(operation)) addArithmetic(operation.slice(1), names);
  else addExpansions(operation, names);
}

/** Adds every variable `$…` expansions and arithmetic placeholders in `text` read. */
function addExpansions(text: string, names: Set<string>): void {
  for (const match of text.matchAll(arithmeticExpansionPattern))
    addArithmetic(decodeExpression(match[1] ?? ""), names);
  for (let index = 0; index < text.length; index++) {
    if (text[index] !== "$") continue;
    const next = text[index + 1] ?? "";
    if (next === "{") {
      const close = closingIndex(text, index + 1, "{", "}");
      if (close === -1) {
        names.add(unboundedReference);
        return;
      }
      addBraceExpansion(text.slice(index + 2, close), names);
      index = close;
    } else {
      const name = /^([A-Za-z_][A-Za-z0-9_]*|[0-9@*#?!$])/.exec(text.slice(index + 1))?.[1];
      if (name !== undefined) names.add(/^[0-9@*#]$/.test(name) ? positionalParameters : name);
    }
  }
}

/**
 * The variables `words` expand: each parameter, every variable in an array subscript, slice or
 * arithmetic expansion, and nested expansions; positional parameters as `@`; an indirect or
 * assigning expansion as `unboundedReference`.
 */
export function referencedVariables(words: readonly string[]): Set<string> {
  const names = new Set<string>();
  for (const word of words) addExpansions(word, names);
  return names;
}

/** Whether any of `names` changes by itself between commands. */
export function referencesVolatile(names: ReadonlySet<string>): boolean {
  return [...names].some((name) => volatileVariables.has(name));
}

const declaringBuiltins = new Set(["export", "declare", "local", "typeset", "readonly"]);
const nameListBuiltins = new Set(["unset", "read", "mapfile", "readarray"]);
const opaqueBuiltins = new Set(["eval", "source", ".", "let"]);

/**
 * The variables `command` can change in the running shell, through any execution prefix
 * (Review DR4); `*` when it could be any, including behind a prefix that cannot be followed.
 */
export function mutatedVariables(command: ShellCommand): Set<string> {
  const names = new Set<string>();
  for (const word of command.words) {
    const name = assignment.exec(unquoted(word))?.[1];
    if (name === undefined) break;
    names.add(name);
  }
  const unwrapped = unwrapExecutionPrefixes(command.words);
  if (unwrapped.kind === "introspection") return names;
  if (unwrapped.kind === "unprovable") return names.add(anyVariable);
  const words = unwrapped.words.map(unquoted);
  const index = 0;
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
  else if (opaqueBuiltins.has(builtin) || arithmeticCommandPattern.test(builtin))
    names.add(anyVariable);
  return names;
}
