/**
 * Projects a real build command onto the `cargo tree` selection whose dependency graph it
 * compiles (pq-cryptography/DEL-03, Track 2 v7 §3).
 *
 * `cargo tree` takes package, feature, target-triple and edge-kind selectors but not target
 * selectors, so each build's arguments are projected field by field:
 * - `-p`/`--package`, `--workspace`, `--exclude`, `--features`, `--all-features`,
 *   `--no-default-features`, `--target` and `--manifest-path` are kept;
 * - `cargo install --path <dir>` becomes `--manifest-path <dir>/Cargo.toml`;
 * - `worker-build <crate-dir> … -- <cargo-args>` becomes `--manifest-path <crate-dir>/Cargo.toml
 *   --target wasm32-unknown-unknown` plus the projected cargo arguments;
 * - dev edges are included only when the command selects tests, benches or examples
 *   (`--tests`, `--test`, `--benches`, `--bench`, `--examples`, `--example`, `--all-targets`,
 *   or the `test` / `nextest` subcommands); features never imply dev edges;
 * - target selectors are then dropped.
 *
 * Node built-ins only, so a release checkout can run it before `pnpm install`.
 */

export type GraphRole = "native-tls" | "native-no-ring" | "worker-none";
export const graphRoles: readonly GraphRole[] = ["native-tls", "native-no-ring", "worker-none"];

export function isGraphRole(value: string): value is GraphRole {
  return (graphRoles as readonly string[]).includes(value);
}

export const wasmTarget = "wasm32-unknown-unknown";

/** The graph one build compiles, as `cargo tree` can select it. */
export interface GraphSelection {
  readonly manifestPath: string | undefined;
  readonly packages: readonly string[];
  readonly workspace: boolean;
  readonly excluded: readonly string[];
  readonly features: readonly string[];
  readonly allFeatures: boolean;
  readonly noDefaultFeatures: boolean;
  readonly target: string | undefined;
  readonly devEdges: boolean;
}

const devTargetFlags = new Set(["--tests", "--benches", "--examples", "--all-targets"]);
const devTargetValueOptions = new Set(["--test", "--bench", "--example"]);
const droppedTargetFlags = new Set(["--bins", "--lib", "--doc"]);
const droppedTargetValueOptions = new Set(["--bin"]);
/** Options whose value says nothing about the dependency graph. */
const inertValueOptions = new Set([
  "--archive-file",
  "--profile",
  "--message-format",
  "-E",
  "--filterset",
  "--partition",
  "--test-threads",
  "-j",
  "--jobs",
  "--color",
  "--status-level",
  "--final-status-level",
  "--success-output",
  "--failure-output",
  "--no-tests",
  "--root",
  "--target-dir",
  "--version",
  "--out-dir",
  "--config",
  "--cargo-metadata",
  "--binaries-metadata",
  "--workspace-remap",
  "--run-ignored",
  "--retries",
  "--config-file",
  "--tool-config-file",
  "--cargo-profile",
  "--build-jobs",
]);
const inertFlags = new Set([
  "--locked",
  "--offline",
  "--frozen",
  "--release",
  "--debug",
  "--timings",
  "--no-run",
  "--no-deps",
  "--no-fail-fast",
  "--no-capture",
  "--nocapture",
  "--quiet",
  "-q",
  "--verbose",
  "-v",
  "--keep-going",
  "--force",
  "--dev",
  "--no-opt",
]);
/** Commands that compile, and whether their own selection includes test targets. */
const compilingCargoVerbs = new Map<string, boolean>([
  ["build", false],
  ["check", false],
  ["clippy", false],
  ["rustc", false],
  ["doc", false],
  ["run", false],
  ["install", false],
  ["test", true],
]);
const compilingNextestVerbs = new Set(["archive", "run", "list"]);

/** The command without leading `NAME=value` environment assignments. */
export function withoutEnvironment(command: readonly string[]): readonly string[] {
  let start = 0;
  while (start < command.length && /^[A-Za-z_][A-Za-z0-9_]*=/.test(command[start] ?? "")) start++;
  return command.slice(start);
}

/**
 * The executable a command word runs, as its basename: quotes, any POSIX or Windows directory
 * prefix and a trailing `.exe` removed (`/usr/bin/cargo`, `C:\cargo\bin\cargo.exe` → `cargo`).
 */
export function executableName(word: string | undefined): string {
  return (
    (word ?? "")
      .replace(/^["']|["']$/g, "")
      .split(/[/\\]/)
      .at(-1)
      ?.replace(/\.exe$/i, "") ?? ""
  );
}

interface SelectionDraft {
  manifestPath: string | undefined;
  packages: string[];
  workspace: boolean;
  excluded: string[];
  features: string[];
  allFeatures: boolean;
  noDefaultFeatures: boolean;
  target: string | undefined;
  devEdges: boolean;
}

function splitFeatures(value: string): string[] {
  return value.split(/[\s,]+/).filter((token) => token !== "");
}

/** Reads cargo selection arguments into `draft`; positional words are refused unless allowed. */
function readCargoArguments(
  arguments_: readonly string[],
  draft: SelectionDraft,
  positionalAllowed: boolean,
): void {
  for (let index = 0; index < arguments_.length; index++) {
    const word = arguments_[index] ?? "";
    if (word === "--") return;
    const equals = word.startsWith("--") ? word.indexOf("=") : -1;
    const name = equals === -1 ? word : word.slice(0, equals);
    const inline = equals === -1 ? undefined : word.slice(equals + 1);
    const value = (): string => {
      if (inline !== undefined) return inline;
      const next = arguments_[index + 1];
      if (next === undefined) throw new Error(`${name} needs a value`);
      index++;
      return next;
    };
    switch (name) {
      case "-p":
      case "--package":
        draft.packages.push(value());
        break;
      case "--workspace":
      case "--all":
        draft.workspace = true;
        break;
      case "--exclude":
        draft.excluded.push(value());
        break;
      case "-F":
      case "--features":
        draft.features.push(...splitFeatures(value()));
        break;
      case "--all-features":
        draft.allFeatures = true;
        break;
      case "--no-default-features":
        draft.noDefaultFeatures = true;
        break;
      case "--target":
        draft.target = value();
        break;
      case "--manifest-path":
        draft.manifestPath = value();
        break;
      case "--path":
        draft.manifestPath = `${value().replace(/\/+$/, "")}/Cargo.toml`;
        break;
      default:
        if (devTargetFlags.has(name)) draft.devEdges = true;
        else if (devTargetValueOptions.has(name)) {
          draft.devEdges = true;
          value();
        } else if (droppedTargetValueOptions.has(name) || inertValueOptions.has(name)) value();
        else if (droppedTargetFlags.has(name) || inertFlags.has(name)) {
          // Target selection without test targets, or an option that leaves the graph alone.
        } else if (name.startsWith("-"))
          throw new Error(`unsupported cargo option ${name}; teach the projection what it selects`);
        else if (!positionalAllowed)
          throw new Error(`unexpected positional argument ${word} in a cargo selection`);
    }
  }
}

function emptyDraft(): SelectionDraft {
  return {
    manifestPath: undefined,
    packages: [],
    workspace: false,
    excluded: [],
    features: [],
    allFeatures: false,
    noDefaultFeatures: false,
    target: undefined,
    devEdges: false,
  };
}

/**
 * The graph `command` compiles. Throws for a command that compiles nothing it can name, or an
 * option the projection does not know (it fails closed rather than guess).
 */
export function projectBuildCommand(command: readonly string[]): GraphSelection {
  const words = withoutEnvironment(command);
  const draft = emptyDraft();
  const tool = executableName(words[0]);
  if (tool === "worker-build") {
    const crateDirectory = words.slice(1).find((word, index, rest) => {
      if (word.startsWith("-")) return false;
      const previous = rest[index - 1];
      return (
        previous === undefined ||
        !["--profile", "--out-dir", "--out-name", "--mode"].includes(previous)
      );
    });
    if (crateDirectory === undefined || crateDirectory === "--")
      throw new Error("worker-build names no crate directory");
    const separator = words.indexOf("--");
    readCargoArguments(separator === -1 ? [] : words.slice(separator + 1), draft, false);
    draft.manifestPath = `${crateDirectory.replace(/\/+$/, "")}/Cargo.toml`;
    if (draft.target !== undefined && draft.target !== wasmTarget)
      throw new Error(`worker-build cargo arguments name target ${draft.target}`);
    draft.target = wasmTarget;
    return draft;
  }
  if (tool !== "cargo") throw new Error(`${words[0] ?? "(empty)"} is not cargo or worker-build`);
  const verb = words[1];
  if (verb === "nextest") {
    const subcommand = words[2] ?? "";
    if (!compilingNextestVerbs.has(subcommand))
      throw new Error(`cargo nextest ${subcommand} does not compile a selection`);
    draft.devEdges = true;
    readCargoArguments(words.slice(3), draft, true);
    return draft;
  }
  const testTargets = compilingCargoVerbs.get(verb ?? "");
  if (testTargets === undefined)
    throw new Error(`cargo ${verb ?? ""} does not compile a selection`);
  draft.devEdges = testTargets;
  readCargoArguments(words.slice(2), draft, verb === "test");
  return draft;
}

/** `cargo tree` arguments (after `cargo tree`) for `selection`, at `target` when it names none. */
export function cargoTreeArguments(selection: GraphSelection, target?: string): string[] {
  const arguments_ = [
    "--locked",
    "--prefix",
    "none",
    "--color",
    "never",
    "-e",
    selection.devEdges ? "normal,build,dev" : "normal,build",
    "--format",
    "{p}|{f}",
  ];
  if (selection.manifestPath !== undefined)
    arguments_.push("--manifest-path", selection.manifestPath);
  for (const name of selection.packages) arguments_.push("-p", name);
  if (selection.workspace) arguments_.push("--workspace");
  for (const name of selection.excluded) arguments_.push("--exclude", name);
  if (selection.features.length > 0) arguments_.push("--features", selection.features.join(","));
  if (selection.allFeatures) arguments_.push("--all-features");
  if (selection.noDefaultFeatures) arguments_.push("--no-default-features");
  const triple = selection.target ?? target;
  if (triple !== undefined) arguments_.push("--target", triple);
  return arguments_;
}

/** One workspace member, as `cargo metadata --no-deps` describes it. */
export interface WorkspaceMember {
  readonly name: string;
  readonly manifestPath: string;
  readonly features: readonly string[];
}

/**
 * Each selected workspace member on its own, keeping only the features that apply to it (F9):
 * its own feature names, `<member>/<feature>` for itself, and `<dependency>/<feature>` for
 * non-members; a sibling member's `<sibling>/<feature>` is dropped, because it would make
 * `cargo tree -p <member>` exit 101 and because borrowing it is how a sibling hides a missing
 * feature. Target, default-feature and edge policy stay as invoked.
 */
export function perPackageSelections(
  selection: GraphSelection,
  members: readonly WorkspaceMember[],
): GraphSelection[] {
  const memberNames = new Set(members.map((member) => member.name));
  let selected: string[];
  if (selection.manifestPath !== undefined) return [selection];
  if (selection.workspace) {
    for (const name of selection.excluded)
      if (!memberNames.has(name)) throw new Error(`--exclude ${name} is not a workspace member`);
    selected = members
      .map((member) => member.name)
      .filter((name) => !selection.excluded.includes(name));
  } else selected = selection.packages.map(packageNameOfSpec);
  if (selected.length === 0) throw new Error("the selection names no workspace member");
  return selected.map((name) => {
    const member = members.find((candidate) => candidate.name === name);
    if (member === undefined) throw new Error(`-p ${name} is not a workspace member`);
    const features = selection.features.filter((token) => {
      const slash = token.indexOf("/");
      if (slash === -1) return member.features.includes(token);
      const owner = token.slice(0, slash).replace(/\?$/, "");
      return owner === name || !memberNames.has(owner);
    });
    return {
      ...selection,
      manifestPath: undefined,
      packages: [name],
      workspace: false,
      excluded: [],
      features,
    };
  });
}

/**
 * The package name a `-p` package ID spec selects, by Cargo's own rule: `name[@version]`, or
 * `[kind+]url[#fragment]` whose fragment is `name[@version]`, or a bare version, in which case
 * (as with no fragment) the name is the URL's last path segment.
 */
export function packageNameOfSpec(spec: string): string {
  if (!spec.includes("://")) return spec.split("@")[0] ?? spec;
  const hash = spec.indexOf("#");
  const fragment = hash === -1 ? "" : spec.slice(hash + 1);
  const fragmentName = fragment.split("@")[0] ?? "";
  if (fragmentName !== "" && !/^\d/.test(fragmentName)) return fragmentName;
  const url = hash === -1 ? spec : spec.slice(0, hash);
  const lastSegment = url.replace(/\/+$/, "").split("/").pop();
  if (lastSegment === undefined || lastSegment === "")
    throw new Error(`package ID spec ${spec} names no package`);
  return decodeURIComponent(lastSegment);
}

/** Root package names `selection` must show in its graph, when it names them. */
export function selectionRoots(selection: GraphSelection): readonly string[] {
  return selection.packages.map(packageNameOfSpec);
}
