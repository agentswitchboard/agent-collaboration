/**
 * Puts the TLS provider graph gate in front of a process runner (pq-cryptography/DEL-03 F8).
 *
 * The returned runner classifies every `cargo` / `worker-build` command it is given. A command
 * that compiles runs only after `assertTlsProviderGraph` approved that exact argv, working
 * directory and environment; read-only, clean, archive-consumer and tool-install commands run
 * as given; an unclassified one is refused without running. Anything else runs as given.
 */
import {
  assertTlsProviderGraph,
  runGatedBuild,
  type BuildInvocation,
  type GraphGate,
} from "./assert-tls-provider-graph.ts";
import { classifyBuildCommand, defaultGateRole, isBuildTool } from "./tls-build-classification.ts";
import type { CommandRunner } from "./ungated-process.ts";

export function gatedRunner(
  raw: CommandRunner,
  gate: GraphGate = assertTlsProviderGraph,
): CommandRunner {
  return (command, options) => {
    if (!isBuildTool(command)) return raw(command, options);
    const classification = classifyBuildCommand(command);
    switch (classification.kind) {
      case "unclassified":
        throw new Error(
          `refusing ${command.join(" ")}: ${classification.reason}; classify it before running it`,
        );
      case "graph-build":
      case "non-tls-export": {
        const invocation: BuildInvocation = {
          command,
          ...(options.cwd === undefined ? {} : { cwd: options.cwd }),
          ...(options.env === undefined ? {} : { env: options.env }),
        };
        return runGatedBuild(
          invocation,
          classification.kind === "non-tls-export" ? "native-no-ring" : defaultGateRole(command),
          (approved) => raw(approved.command, options),
          gate,
          { runner: raw },
        );
      }
      case "archive-consumer":
      case "tool-install":
      case "read-only-inspect":
      case "artifact-clean":
        return raw(command, options);
    }
  };
}
