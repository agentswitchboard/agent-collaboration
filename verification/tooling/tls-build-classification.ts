/**
 * Classifies one `cargo …` / `worker-build …` invocation by what it does to the dependency
 * graph (pq-cryptography/DEL-03 R12, F7). Every invocation the drift scanner or the gated
 * process runner meets gets exactly one class, and anything it does not recognise is
 * `unclassified`, which both treat as a failure:
 * - `graph-build`: compiles a selection (`build`, `check`, `clippy`, `test`, `rustc`, `doc`,
 *   `run`, `install --path`, `nextest archive|list|run` without prebuilt binaries,
 *   `worker-build`); it needs a TLS provider graph gate first;
 * - `non-tls-export`: the release schema exporter, gated as `native-no-ring`;
 * - `archive-consumer`: `nextest run` over prebuilt binaries (`--binaries-metadata` /
 *   `--archive-file`), which compiles nothing;
 * - `tool-install`: `cargo install` of an external tool, or the pinned `worker-build --version`;
 * - `read-only-inspect`: exactly `fmt`, `tree`, `deny`, `audit`, `fetch`, `metadata`;
 * - `artifact-clean`: exactly `cargo clean`, which deletes build output and compiles nothing.
 *
 * Node built-ins only, so a release checkout can run it before `pnpm install`.
 */
import {
  executableName,
  withoutEnvironment,
  wasmTarget,
  type GraphRole,
} from "./tls-graph-projection.ts";

export type InvocationClass =
  | "graph-build"
  | "non-tls-export"
  | "archive-consumer"
  | "tool-install"
  | "read-only-inspect"
  | "artifact-clean"
  | "unclassified";

export const readOnlyInspectVerbs: readonly string[] = [
  "fmt",
  "tree",
  "deny",
  "audit",
  "fetch",
  "metadata",
];
const compilingVerbs = new Set(["build", "check", "clippy", "test", "rustc", "doc", "run"]);

export interface InvocationClassification {
  readonly kind: InvocationClass;
  /** Gate roles that may approve it; empty when it needs no gate. */
  readonly roles: readonly GraphRole[];
  readonly reason: string;
}

const toolName = executableName;

/**
 * Whether `name` (an executable basename) can compile Rust: `cargo`, a `cargo-<subcommand>`
 * executable, or `worker-build`. A `cargo-<subcommand>` one is never classified, so it fails.
 */
export function isBuildToolName(name: string): boolean {
  return name === "cargo" || name === "worker-build" || name.startsWith("cargo-");
}

/** Whether the command's executable (after environment assignments) can compile Rust. */
export function isBuildTool(command: readonly string[]): boolean {
  return isBuildToolName(toolName(withoutEnvironment(command)[0]));
}

function targetsWasm(words: readonly string[]): boolean {
  return words.some(
    (word, index) =>
      word === `--target=${wasmTarget}` || (word === "--target" && words[index + 1] === wasmTarget),
  );
}

function gateRolesFor(words: readonly string[]): readonly GraphRole[] {
  return targetsWasm(words) ? ["worker-none"] : ["native-tls", "native-no-ring"];
}

/** The class of `command`, a `cargo …` or `worker-build …` argv. */
export function classifyBuildCommand(command: readonly string[]): InvocationClassification {
  const words = withoutEnvironment(command);
  const tool = toolName(words[0]);
  const rest = words.slice(1);
  if (tool === "worker-build") {
    if (rest.length === 1 && rest[0] === "--version")
      return { kind: "tool-install", roles: [], reason: "pinned worker-build version probe" };
    return { kind: "graph-build", roles: ["worker-none"], reason: "worker-build compiles wasm32" };
  }
  if (tool !== "cargo") return { kind: "unclassified", roles: [], reason: `${tool} is not cargo` };
  const verb = rest[0] ?? "";
  if (readOnlyInspectVerbs.includes(verb))
    return { kind: "read-only-inspect", roles: [], reason: `cargo ${verb} compiles nothing` };
  if (verb === "clean")
    return { kind: "artifact-clean", roles: [], reason: "cargo clean deletes build output" };
  if (verb === "install") {
    if (rest.some((word) => word === "--path" || word.startsWith("--path=")))
      return { kind: "graph-build", roles: gateRolesFor(rest), reason: "cargo install --path" };
    return { kind: "tool-install", roles: [], reason: "cargo install of an external tool" };
  }
  if (verb === "nextest") {
    const subcommand = rest[1] ?? "";
    if (
      subcommand === "run" &&
      rest.some((word) => /^--(binaries-metadata|archive-file)\b/.test(word))
    )
      return { kind: "archive-consumer", roles: [], reason: "nextest run over prebuilt binaries" };
    if (["archive", "list", "run"].includes(subcommand))
      return {
        kind: "graph-build",
        roles: gateRolesFor(rest),
        reason: `cargo nextest ${subcommand}`,
      };
    return { kind: "unclassified", roles: [], reason: `unknown nextest subcommand ${subcommand}` };
  }
  if (
    verb === "build" &&
    rest.includes("collaboration-protocol") &&
    rest.includes("--example") &&
    rest.includes("export_protocol_types")
  )
    return { kind: "non-tls-export", roles: ["native-no-ring"], reason: "release schema exporter" };
  if (compilingVerbs.has(verb))
    return { kind: "graph-build", roles: gateRolesFor(rest), reason: `cargo ${verb}` };
  return { kind: "unclassified", roles: [], reason: `unknown cargo verb ${verb || "(none)"}` };
}

/** The gate role a helper's compiling command is checked with when it names none. */
export function defaultGateRole(command: readonly string[]): GraphRole {
  const roles = classifyBuildCommand(command).roles;
  return roles.includes("worker-none") ? "worker-none" : "native-no-ring";
}
