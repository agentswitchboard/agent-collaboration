// Switchboard Claude Native SDK live verification driver (DEL-11 / R44 / V4 / V9 / V11).
// Usage: node verification/observations/providers/claude-sdk/claude-sdk-live.ts --help
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { once } from "node:events";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { z } from "zod";
import {
  qualifyClaudeSdkPackage,
  resolveGlobalClaude,
} from "../../runtime/runtime-qualification.ts";
import { runBridgeLiveChecks, type LiveCheckRow } from "./bridge-journeys.ts";

export type { LiveCheckRow };

const USAGE = `usage: node verification/observations/providers/claude-sdk/claude-sdk-live.ts [options]

Drives Switchboard's Claude Native SDK verification checks against isolated temporary roots
(never touching production ~/.codex-router, shared ~/.codex-router-debug, or ports 19741/19742):

  --mode <doctor|host-smoke|bridge-live|all>  Check suite to run (default: all)
  --repo <PATH>                               Switchboard harness router checkout root
  --sdk-path <PATH>                           Pinned @anthropic-ai/claude-agent-sdk (>= 0.3.341)
  --claude-executable <PATH>                  Global Claude CLI executable (default: Host PATH)
  --evidence <DIR>                            Fresh directory for report.json, report.md & wire logs
  --export-m3 <FILE.jsonl>                    Optional path to write live M3 Item JSONL examples
  --help, -h                                  Print this help and exit without touching files
`;

const doctorReportSchema = z.looseObject({
  version: z.string(),
  claude_sdk: z
    .looseObject({
      global_claude: z.string().nullable(),
      node_version: z.string().nullable(),
      installed_version: z.string().nullable(),
      sdk_path: z.string().nullable(),
      warning: z.string().nullable(),
    })
    .nullable()
    .optional(),
});

async function allocateLoopbackPort(): Promise<number> {
  const server = createServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  server.close();
  if (address === null || typeof address === "string") {
    throw new Error("unable to allocate loopback port");
  }
  return address.port;
}

function makeTempDir(prefix: string): string {
  const directory = mkdtempSync(join("/tmp", prefix));
  chmodSync(directory, 0o700);
  return directory;
}

function runDoctorChecks(input: {
  readonly routerBinary: string;
  readonly sdkPath: string;
  readonly pathEnv: string;
}): LiveCheckRow[] {
  const rows: LiveCheckRow[] = [];
  const root = makeTempDir("sb-sdk-doc-");
  try {
    const valid = spawnSync(input.routerBinary, ["doctor", "--router-root", root, "--json"], {
      encoding: "utf8",
      env: { ...process.env, PATH: input.pathEnv, SWITCHBOARD_CLAUDE_SDK_PATH: input.sdkPath },
      timeout: 45_000,
    });
    if (valid.status !== 0) {
      rows.push({
        id: "doctor-valid-sdk",
        status: "failed",
        detail: `exit=${String(valid.status)} stderr=${valid.stderr.trim()}`,
      });
    } else {
      const sdk = doctorReportSchema.parse(JSON.parse(valid.stdout)).claude_sdk;
      const ok =
        sdk !== null &&
        sdk !== undefined &&
        sdk.global_claude !== null &&
        sdk.installed_version === "0.3.341" &&
        sdk.node_version !== null &&
        sdk.warning === null;
      rows.push({
        id: "doctor-valid-sdk",
        status: ok ? "passed" : "failed",
        detail: JSON.stringify(sdk),
      });
    }

    const invalid = spawnSync(input.routerBinary, ["doctor", "--router-root", root, "--json"], {
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: input.pathEnv,
        SWITCHBOARD_CLAUDE_SDK_PATH: "/nonexistent/switchboard-claude-sdk",
      },
      timeout: 45_000,
    });
    const parsedInvalid =
      invalid.status === 0 ? doctorReportSchema.parse(JSON.parse(invalid.stdout)).claude_sdk : null;
    const warning = parsedInvalid?.warning ?? "";
    rows.push({
      id: "doctor-invalid-sdk-negative",
      status:
        invalid.status === 0 && parsedInvalid?.installed_version === null && warning.length > 0
          ? "passed"
          : "failed",
      detail: warning || `exit=${String(invalid.status)}`,
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
  return rows;
}

function signalProcessGroup(child: ChildProcess, signal: NodeJS.Signals): void {
  if (child.pid !== undefined) {
    try {
      process.kill(-child.pid, signal);
      return;
    } catch {
      // fall back to direct child signal if not a group leader
    }
  }
  child.kill(signal);
}

function reapOwnedTempProcesses(ownedPaths: readonly string[]): void {
  const probe = spawnSync("/bin/ps", ["-axo", "pid=,command="], { encoding: "utf8" });
  if (probe.status !== 0) return;
  for (const line of probe.stdout.split("\n")) {
    const trimmed = line.trim();
    if (trimmed.length === 0) continue;
    const space = trimmed.indexOf(" ");
    if (space < 0) continue;
    const pid = Number(trimmed.slice(0, space));
    const command = trimmed.slice(space + 1);
    if (!Number.isInteger(pid) || pid <= 1 || pid === process.pid) continue;
    if (ownedPaths.some((owned) => command.includes(owned))) {
      try {
        process.kill(pid, "SIGTERM");
      } catch {
        // already exited
      }
    }
  }
}

async function stopChild(child: ChildProcess, ownedPaths: readonly string[] = []): Promise<void> {
  if (child.exitCode === null) {
    signalProcessGroup(child, "SIGTERM");
    await new Promise<void>((resolveExit) => {
      const timer = setTimeout(() => {
        if (child.exitCode === null) signalProcessGroup(child, "SIGKILL");
        resolveExit();
      }, 6_000);
      child.once("exit", () => {
        clearTimeout(timer);
        resolveExit();
      });
    });
  }
  if (ownedPaths.length > 0) {
    reapOwnedTempProcesses(ownedPaths);
  }
}

function writeClaudeOnlySettings(root: string): void {
  writeFileSync(
    join(root, "settings.jsonc"),
    JSON.stringify(
      {
        providers: {
          version: 1,
          providers: {
            claude: {
              enabled: true,
              executable: null,
              arguments: [],
              cacheWarm: { enabled: false, everyMinutes: 55, forHours: 8 },
            },
            cursor: { enabled: false, executable: null, arguments: [] },
          },
          workRoots: [],
        },
      },
      null,
      2,
    ),
    { mode: 0o600 },
  );
}

function probeHostEndpointsAndAuth(
  cliBinary: string,
  serviceDirectory: string,
  workDir: string,
): LiveCheckRow[] {
  const listed = spawnSync(
    cliBinary,
    ["endpoints", "list", "--service-directory", serviceDirectory, "--json"],
    { encoding: "utf8", timeout: 15_000 },
  );
  const parsed = z
    .looseObject({
      result: z.looseObject({
        page: z.looseObject({
          records: z.array(z.looseObject({ endpoint: z.looseObject({ endpointId: z.string() }) })),
        }),
      }),
    })
    .safeParse(listed.status === 0 ? JSON.parse(listed.stdout) : null);
  const claude = parsed.success
    ? parsed.data.result.page.records.find((r) => r.endpoint.endpointId === "claude-local")
    : undefined;
  const claudeJson = JSON.stringify(claude ?? null);
  const publishedOk =
    claude !== undefined &&
    claudeJson.includes('"state":"available"') &&
    claudeJson.includes('"transport":"localProtocol"') &&
    claudeJson.includes('"runtimeName":"Claude Agent SDK"') &&
    claudeJson.includes('"runtimeVersion":"0.3.341"');

  const unauth = spawnSync(
    cliBinary,
    [
      "conversation",
      "create",
      "--service-directory",
      serviceDirectory,
      "--endpoint",
      "claude-local",
      "--mode",
      "default",
      "--model",
      "haiku",
      "--access",
      "workspace-write",
      "--cwd",
      workDir,
      "--json",
    ],
    { encoding: "utf8", timeout: 20_000 },
  );
  const combined = `${unauth.stdout}\n${unauth.stderr}`;
  return [
    {
      id: "host-local-protocol-publication",
      status: publishedOk ? "passed" : "failed",
      detail: claudeJson.slice(0, 500),
    },
    {
      id: "host-unauthenticated-create-refused",
      status:
        unauth.status !== 0 &&
        combined.includes('"kind":"authenticationRequired"') &&
        combined.includes('"effect":"none"')
          ? "passed"
          : "failed",
      detail: `exit=${String(unauth.status)} ${combined.trim().slice(0, 300)}`,
    },
  ];
}

async function runHostSmokeChecks(input: {
  readonly routerBinary: string;
  readonly cliBinary: string;
  readonly sdkPath: string;
  readonly pathEnv: string;
}): Promise<LiveCheckRow[]> {
  const root = makeTempDir("sb-sdk-host-");
  const sockDir = makeTempDir("sb-sdk-sock-");
  const workDir = makeTempDir("sb-sdk-work-");
  const port = await allocateLoopbackPort();
  writeClaudeOnlySettings(root);
  const host = spawn(
    input.routerBinary,
    [
      "host",
      "--router-root",
      root,
      "--port",
      String(port),
      "--mcp-bind",
      "127.0.0.1:0",
      "--claude-sdk-path",
      input.sdkPath,
    ],
    {
      env: {
        ...process.env,
        PATH: input.pathEnv,
        CODEX_ROUTER_DEBUG_APP_SERVER_SOCKET: join(sockDir, "app.sock"),
      },
      detached: true,
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  const stderrChunks: string[] = [];
  host.stderr.on("data", (chunk: Buffer) => stderrChunks.push(chunk.toString("utf8")));
  try {
    const serviceDirectory = join(root, "agent-communication");
    const serviceJson = join(serviceDirectory, "service.json");
    const deadline = Date.now() + 30_000;
    while (!existsSync(serviceJson) && Date.now() < deadline && host.exitCode === null) {
      await new Promise<void>((resolveDelay) => setTimeout(resolveDelay, 200));
    }
    if (!existsSync(serviceJson)) {
      return [
        {
          id: "host-local-protocol-publication",
          status: "failed",
          detail: `service.json not published (exit=${String(host.exitCode)}): ${stderrChunks.join("").slice(-300)}`,
        },
      ];
    }
    return probeHostEndpointsAndAuth(input.cliBinary, serviceDirectory, workDir);
  } finally {
    await stopChild(host, [root, sockDir]);
    rmSync(root, { recursive: true, force: true });
    rmSync(sockDir, { recursive: true, force: true });
    rmSync(workDir, { recursive: true, force: true });
  }
}

export function renderMarkdownReport(input: {
  readonly mode: string;
  readonly sdkVersion: string;
  readonly rows: readonly LiveCheckRow[];
}): string {
  const lines = [
    "# Switchboard Claude Native SDK Verification Report",
    "",
    `- **Mode:** \`${input.mode}\``,
    `- **SDK Version:** \`${input.sdkVersion}\``,
    "",
    "| Check | Status | Detail |",
    "| --- | --- | --- |",
    ...input.rows.map(
      (row) => `| \`${row.id}\` | ${row.status} | ${row.detail.replaceAll("|", "\\|")} |`,
    ),
    "",
  ];
  return lines.join("\n");
}

async function main(argv: readonly string[]): Promise<number> {
  if (argv.includes("--help") || argv.includes("-h")) {
    process.stdout.write(USAGE);
    return 0;
  }
  const { values } = parseArgs({
    args: [...argv],
    options: {
      mode: { type: "string", default: "all" },
      repo: { type: "string" },
      "sdk-path": { type: "string" },
      "claude-executable": { type: "string" },
      evidence: { type: "string" },
      "export-m3": { type: "string" },
    },
  });
  const mode = z.enum(["doctor", "host-smoke", "bridge-live", "all"]).parse(values.mode);
  const repoRoot = resolve(values.repo ?? join(import.meta.dirname, "../../../.."));
  const sdkPath = resolve(
    values["sdk-path"] ??
      join(repoRoot, "verification/node_modules/@anthropic-ai/claude-agent-sdk"),
  );
  const sdk = qualifyClaudeSdkPackage(sdkPath);
  const pathEnv = `${process.env["HOME"] ?? ""}/.local/bin:${process.env["PATH"] ?? ""}`;
  const claudeExecutable = values["claude-executable"] ?? resolveGlobalClaude(pathEnv);
  const evidenceDir = resolve(values.evidence ?? makeTempDir("sb-sdk-evidence-"));
  const routerBinary = join(repoRoot, "target/debug/codex-router");
  const cliBinary = join(repoRoot, "target/debug/agent-collaboration");
  const projectorBinary = join(repoRoot, "target/debug/examples/project_m3_examples");
  const bridgePath = join(repoRoot, "crates/claude-sdk-harness/src/claude_sdk_bridge.mjs");

  const rows: LiveCheckRow[] = [];
  if (mode === "doctor" || mode === "all") {
    rows.push(...runDoctorChecks({ routerBinary, sdkPath: sdk.packageDirectory, pathEnv }));
  }
  if (mode === "host-smoke" || mode === "all") {
    rows.push(
      ...(await runHostSmokeChecks({
        routerBinary,
        cliBinary,
        sdkPath: sdk.packageDirectory,
        pathEnv,
      })),
    );
  }
  if (mode === "bridge-live" || mode === "all") {
    rows.push(
      ...(await runBridgeLiveChecks({
        bridgePath,
        sdkEntryPath: sdk.canonicalEntryPath,
        claudeExecutable,
        projectorBinary,
        evidenceDir,
        exportM3Path: values["export-m3"] === undefined ? undefined : resolve(values["export-m3"]),
      })),
    );
  }

  mkdirSync(evidenceDir, { recursive: true, mode: 0o700 });
  writeFileSync(
    join(evidenceDir, "report.json"),
    `${JSON.stringify({ mode, sdkVersion: sdk.version, sdkSha256: sdk.sha256, claudeExecutable, rows }, null, 2)}\n`,
    { mode: 0o600 },
  );
  const markdown = renderMarkdownReport({ mode, sdkVersion: sdk.version, rows });
  writeFileSync(join(evidenceDir, "report.md"), markdown, { mode: 0o600 });
  process.stdout.write(markdown);
  return rows.every((row) => row.status === "passed") ? 0 : 1;
}

if (import.meta.main) {
  process.exitCode = await main(process.argv.slice(2));
}
