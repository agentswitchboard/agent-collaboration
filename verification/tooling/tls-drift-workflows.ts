/**
 * Workflow half of the TLS provider drift scanner (pq-cryptography/DEL-03 R12, F7, F8,
 * Verifier O1, O2, RC1, RC2).
 *
 * Reads every step's `run:` script, finds every `cargo …` / `worker-build …` simple command
 * (including inside `$(…)` substitutions, loops and conditionals, and behind execution prefixes
 * such as `command -p` or `env FOO=1`, Review DR4; any command behind a prefix that cannot be
 * followed, such as `env -S '…'`, fails, Review DR6) and classifies it
 * (`tls-build-classification.ts`). A compiling command needs a gate
 *   node verification/tooling/assert-tls-provider-graph.ts <role> [--per-package] -- <same words>
 * whose words equal the build's words (environment assignments and redirections aside), whose
 * role the build accepts, and which is certain to have run, and failed the step on refusal,
 * before the build, over the same values:
 * - it comes earlier, in the build's own block or an enclosing one (never another branch, a
 *   loop body the build is outside, a condition list, a `case` arm, a substitution or another
 *   function body);
 * - nothing can skip it (`… && gate`, `… || gate`), and its failure is not ignored (`|| …`, `&`,
 *   a pipeline, `!`, or `set +e` in the step); a gate followed by `&&` guards only its own list;
 * - `errexit` is on where it runs: not inside a compound command that is negated or followed by
 *   `||` / `&&`, nor inside a function called (directly or through another function) as a
 *   condition, negated, or before `||` / `&&`;
 * - no variable its argv reads can change between it and the build, including around a loop
 *   the build is inside and the gate is not, or inside any function of the step, and including
 *   assignments after `time` (Review DR9); a change in a subshell or substitution the build is
 *   outside does not reach it. Reads include array subscripts, slices, nested and arithmetic
 *   expansions; an indirect or assigning expansion cannot be bounded and approves nothing;
 * - the working directory cannot change between it and the build (`cd`, `pushd`, `popd`,
 *   `eval`, `source`, also behind `command` / `builtin` and other execution prefixes, a prefix
 *   that cannot be followed, a function that can, or a dynamic call when one exists), whatever
 *   the argv reads (Review DR1, DR4).
 * A step whose control flow cannot be followed approves nothing.
 */
import {
  anyVariable,
  changesWorkingDirectory,
  directoryChangingFunctions,
  errexitSuppressedFunctions,
  followControlFlow,
  invokedName,
  invokesDynamically,
  mutatedVariables,
  referencedVariables,
  referencesVolatile,
  unboundedReference,
  unwrapExecutionPrefixes,
  type Block,
  type ScopedCommand,
} from "./shell-control-flow.ts";
import { stepEvents, type RunBlock } from "./shell-script-events.ts";
import { classifyBuildCommand, isBuildTool } from "./tls-build-classification.ts";
import { isGraphRole, withoutEnvironment, type GraphRole } from "./tls-graph-projection.ts";

export type { RunBlock } from "./shell-script-events.ts";

export const gateScript = "verification/tooling/assert-tls-provider-graph.ts";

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

interface GateCall {
  readonly command: ScopedCommand;
  readonly role: GraphRole | undefined;
  readonly words: readonly string[];
  readonly ignored: boolean;
}

function gateCall(command: ScopedCommand, stepIgnoresErrors: boolean): GateCall | undefined {
  const scriptAt = command.words.findIndex(
    (word) => word.replace(/^["']|["']$/g, "") === gateScript,
  );
  if (command.words[0] !== "node" || scriptAt !== 1) return undefined;
  const separator = command.words.indexOf("--");
  const role = command.words[2];
  const flags = command.words.slice(3, separator === -1 ? undefined : separator);
  return {
    command,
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

/**
 * What the step can tell about any gate: its blocks, what every function changes, and where
 * `errexit` is off.
 */
interface StepFlow {
  readonly commands: readonly ScopedCommand[];
  readonly blocks: ReadonlyMap<number, Block>;
  readonly changedInFunctions: ReadonlySet<string>;
  /** Compound blocks opened after `!` or followed by `||` / `&&`. */
  readonly suppressedBlocks: ReadonlySet<number>;
  /** Functions called somewhere `errexit` is off, directly or through another function. */
  readonly suppressedFunctions: ReadonlySet<string>;
  /** Functions whose call can change the working directory. */
  readonly directoryChangers: ReadonlySet<string>;
}

/** Why a refused gate at `command` would not stop the step (Verifier RC2), if it would not. */
function whyErrexitIsOff(command: ScopedCommand, flow: StepFlow): string | undefined {
  for (const id of command.path) {
    const block = flow.blocks.get(id);
    if (flow.suppressedBlocks.has(id))
      return `it runs in a ${block?.kind ?? "compound"} block that is negated or followed by || or &&, so errexit is off inside it`;
    if (block?.kind === "function" && flow.suppressedFunctions.has(block.name ?? ""))
      return `it runs in function ${block.name}, which is called as a condition, negated, or before || or &&, so errexit is off inside it`;
  }
  return undefined;
}

/**
 * A condition's refusal picks a branch instead of stopping the step; `case` arms are not told
 * apart, so a gate in one arm could stand for a build in another.
 */
const kindsAGateCannotRunIn = new Set(["condition", "case"]);

/** Why `gate` may not have run, over the same values, before `build`; undefined when it has. */
function whyGateMayNotHold(
  gate: GateCall,
  build: ScopedCommand,
  flow: StepFlow,
): string | undefined {
  const { command } = gate;
  for (const id of command.path) {
    const kind = flow.blocks.get(id)?.kind;
    if (kind !== undefined && kindsAGateCannotRunIn.has(kind))
      return kind === "condition"
        ? "it runs as a condition, so its refusal does not stop the step"
        : `it runs inside a ${kind} arm`;
  }
  if (!command.path.every((id, at) => build.path[at] === id))
    return "it is in a branch, loop or block the build is outside";
  const errexitOff = whyErrexitIsOff(command, flow);
  if (errexitOff !== undefined) return errexitOff;
  if (command.inSubstitution) return "it runs inside a command substitution";
  if (command.previous === "&&" || command.previous === "||")
    return `it follows ${command.previous}, so it can be skipped`;
  if (command.next === "&&" && command.chain !== build.chain)
    return "it guards only its own && list";
  if (build.path.slice(command.path.length).some((id) => flow.blocks.get(id)?.kind === "function"))
    return "the build is inside a function body";
  const names = referencedVariables(gate.words);
  if (referencesVolatile(names)) return "its argv expands a variable bash changes by itself";
  if (names.has(unboundedReference))
    return "its argv has an expansion whose inputs cannot be bounded (indirect, assigning or unclosed)";
  /** `$name` for the first argv variable `changed` covers, or `every variable` for eval-like. */
  const changedOf = (changed: ReadonlySet<string>): string | undefined => {
    if (names.size === 0) return undefined;
    if (changed.has(anyVariable)) return "every variable";
    const name = [...names].find((candidate) => changed.has(candidate));
    return name === undefined ? undefined : `$${name}`;
  };
  const inFunctions = changedOf(flow.changedInFunctions);
  if (inFunctions !== undefined) return `a function in this step can change ${inFunctions}`;
  for (const candidate of flow.commands.slice(command.index + 1, build.index)) {
    if (isIsolatedFromBuild(candidate, build, flow)) continue;
    const changed = changedOf(mutatedVariables(candidate));
    if (changed !== undefined)
      return `${changed} changes at line ${candidate.line}, between the gate and the build`;
  }
  for (const id of build.path.slice(command.path.length)) {
    const block = flow.blocks.get(id);
    if (block?.kind !== "loop") continue;
    for (const candidate of flow.commands.slice(block.start, block.end)) {
      if (isIsolatedFromBuild(candidate, build, flow)) continue;
      const changed = changedOf(mutatedVariables(candidate));
      if (changed !== undefined)
        return `${changed} changes at line ${candidate.line}, inside a loop the build repeats in`;
    }
  }
  return whyDirectoryMayChange(command, build, flow);
}

/**
 * Whether `candidate` runs where nothing it changes can reach `build` (Review DR1, DR9): in a
 * substitution or subshell the build is outside, or in a function body that is only being
 * defined (`changedInFunctions` covers what function bodies change).
 */
function isIsolatedFromBuild(
  candidate: ScopedCommand,
  build: ScopedCommand,
  flow: StepFlow,
): boolean {
  if (candidate.inSubstitution && !build.inSubstitution) return true;
  const outside = candidate.path.filter((id) => !build.path.includes(id));
  return outside.some((id) => ["subshell", "function"].includes(flow.blocks.get(id)?.kind ?? ""));
}

/**
 * Why the working directory may differ between `gate` and `build` (Review DR1), whatever the
 * argv reads: a directory change, or a call that can make one, between them or anywhere in a
 * loop the build repeats in and the gate is outside. A change in a subshell or substitution the
 * build is outside, or in a function body that is only being defined, does not reach the build.
 */
function whyDirectoryMayChange(
  gate: ScopedCommand,
  build: ScopedCommand,
  flow: StepFlow,
): string | undefined {
  const candidates = flow.commands.slice(gate.index + 1, build.index);
  for (const id of build.path.slice(gate.path.length)) {
    const block = flow.blocks.get(id);
    if (block?.kind === "loop") candidates.push(...flow.commands.slice(block.start, block.end));
  }
  for (const candidate of candidates) {
    if (isIsolatedFromBuild(candidate, build, flow)) continue;
    const name = invokedName(candidate);
    if (
      changesWorkingDirectory(candidate) ||
      flow.directoryChangers.has(name) ||
      (invokesDynamically(candidate) && flow.directoryChangers.size > 0)
    )
      return `the working directory can change at line ${candidate.line} (${name}), between the gate and the build`;
  }
  return undefined;
}

function stepFlow(block: RunBlock): StepFlow | { line: number; reason: string } {
  const flow = followControlFlow(stepEvents(block));
  if (flow.kind === "unfollowable") return flow;
  const changedInFunctions = new Set<string>();
  for (const command of flow.commands)
    if (command.path.some((id) => flow.blocks.get(id)?.kind === "function"))
      for (const name of mutatedVariables(command)) changedInFunctions.add(name);
  return {
    commands: flow.commands,
    blocks: flow.blocks,
    changedInFunctions,
    suppressedBlocks: flow.suppressed,
    suppressedFunctions: errexitSuppressedFunctions(flow),
    directoryChangers: directoryChangingFunctions(flow),
  };
}

/** Every drift violation in one workflow file. */
export function workflowViolations(file: string, workflow: string): string[] {
  const violations: string[] = [];
  for (const block of extractRunBlocks(file, workflow)) {
    const flow = stepFlow(block);
    if (!("commands" in flow)) {
      violations.push(
        `${file}:${flow.line}: the step's control flow cannot be followed (${flow.reason}); its gates approve nothing`,
      );
      continue;
    }
    violations.push(...stepViolations(file, flow));
  }
  return violations;
}

function stepViolations(file: string, flow: StepFlow): string[] {
  const violations: string[] = [];
  const { commands } = flow;
  const stepIgnoresErrors = commands.some(
    (command) =>
      command.words[0] === "set" && command.words.slice(1).some((word) => /^\+\w*e/.test(word)),
  );
  const gates = commands
    .map((command) => gateCall(command, stepIgnoresErrors))
    .filter((gate): gate is GateCall => gate !== undefined);
  for (const command of commands) {
    const where = `${file}:${command.line}`;
    const unwrapped = unwrapExecutionPrefixes(command.words);
    if (unwrapped.kind === "unprovable") {
      // What runs cannot be established (`env -S '…'` holds a whole command in one word), so
      // the step fails whatever its words spell (Review DR6).
      violations.push(
        `${where}: execution prefix cannot be followed (${unwrapped.reason}): ${command.words.join(" ")}`,
      );
      continue;
    }
    if (unwrapped.kind === "introspection" || !isBuildTool(unwrapped.words)) continue;
    // Matched against gates as written (assignments aside): a prefixed build needs a gate with
    // the same prefix, so `env -C dir cargo …` cannot borrow a plain gate (Review DR4).
    const words = withoutEnvironment(command.words);
    const classification = classifyBuildCommand(
      unwrapped.words.map((word) => word.replace(/^["']|["']$/g, "")),
    );
    if (classification.kind === "unclassified") {
      violations.push(
        `${where}: unclassified invocation (${classification.reason}): ${words.join(" ")}`,
      );
      continue;
    }
    if (classification.roles.length === 0) continue;
    const same = (gate: GateCall) =>
      gate.words.length === words.length && gate.words.every((word, at) => word === words[at]);
    const earlier = gates.filter((gate) => gate.command.index < command.index);
    const matching = earlier.filter(same);
    if (matching.length === 0) {
      if (gates.some((gate) => gate.command.index > command.index && same(gate)))
        violations.push(`${where}: late gate: the graph gate runs after ${words.join(" ")}`);
      else if (earlier.length > 0)
        violations.push(
          `${where}: mismatched gate: no earlier gate has the argv ${words.join(" ")} (nearest: ${earlier.at(-1)?.words.join(" ")})`,
        );
      else
        violations.push(`${where}: missing gate before ${classification.kind} ${words.join(" ")}`);
      continue;
    }
    const honoured = matching.filter((gate) => !gate.ignored);
    if (honoured.length === 0) {
      violations.push(`${where}: the gate before ${words.join(" ")} has its failure ignored`);
      continue;
    }
    const reasons = honoured.map((gate) => ({
      gate,
      reason: whyGateMayNotHold(gate, command, flow),
    }));
    const holding = reasons.filter(({ reason }) => reason === undefined).map(({ gate }) => gate);
    if (holding.length === 0) {
      const last = reasons.at(-1);
      violations.push(
        `${where}: the gate at line ${last?.gate.command.line} may not run before ${words.join(" ")}: ${last?.reason}`,
      );
      continue;
    }
    if (
      !holding.some((gate) => gate.role !== undefined && classification.roles.includes(gate.role))
    )
      violations.push(
        `${where}: gate role ${holding.map((gate) => gate.role ?? "(none)").join(", ")} cannot approve ${classification.kind} (needs ${classification.roles.join(" or ")})`,
      );
  }
  return violations;
}
