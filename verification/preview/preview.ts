import { configPath, readSettings, saveSettings, withSettings } from "./preview-config.ts";
import { restartMac } from "./preview-restart.ts";
import { automaticWalk } from "./preview-tui-command.ts";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { z } from "zod";
import { requestIdentity } from "../clients/request-identity.ts";
import { featureNameSchema } from "../observations/features/report.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { runFeatures } from "../release/release-run-features.ts";
import {
  featureReportSchema,
  readJson,
  required,
  switchboardPersonReportSchema,
} from "../release/release-schemas.ts";
import { initializeRoot, signInInstructions } from "./preview-accounts.ts";
import { requiredChecksForCheckouts } from "./preview-required.ts";
import { buildRouter, findWebsite, saveBuildReceipt } from "./preview-build.ts";
import {
  lockCentral,
  newCentralRoot,
  unlockCentral,
  warmCentralAt,
} from "./preview-central-root.ts";
import { initializeCentral } from "./preview-central-warm.ts";
import { liveProviders } from "./preview-providers.ts";
import { liveChecks } from "./preview-live-check.ts";
import { CentralLink, PreviewOwner } from "./preview-central-signin.ts";
import {
  connectionsTo,
  createStateDirectory,
  isChild,
  livingRecords,
  loadState,
  removeStateDirectory,
  renderTeardown,
  snapshotProduction,
  takeDown,
  teardownSucceeded,
} from "./preview-down.ts";
import {
  buildReport,
  renderAddresses,
  renderPreviewReport,
  reportedState,
  reportSucceeded,
  walkNotRun,
  writeReport,
} from "./preview-report.ts";
import {
  macNameSchema,
  walkReportSchema,
  type Checkouts,
  type PreviewRow,
  type PreviewState,
  type ReadyState,
  type RouterBinaries,
  type TeardownReceipt,
  type WalkReport,
} from "./preview-schemas.ts";
import { prepareTui, type TuiBuild } from "./preview-tui.ts";
import {
  bringUp,
  choosePorts,
  flagList,
  PreviewRun,
  readMacLinks,
  runWalkCommand,
  type MacLink,
  type PreviewPorts,
} from "./preview-stack.ts";

const USAGE = `usage: node verification/preview/preview.ts COMMAND [options]

  setup     [--config PATH] [up options] [--tui-scripts-dir DIR] [--no-reuse-built]
  restart-mac --state-dir DIR [--mac mac-a|mac-b]
  up        --state-dir DIR --switchboard-dir PATH [--router-dir PATH] [--tui-dir PATH]
            [--mac-a-root DIR] [--mac-b-root DIR] [--reuse-built] [--allow-dirty] [--json]
  status    --state-dir DIR [--json]
  check     --state-dir DIR --evidence DIR [--features LIST] [--skip-tui-walk]
            [--tui-walk-cmd CMD] [--allow-dirty]
  down      --state-dir DIR [--json]
  run       the options of up and check, without --state-dir; [--keep-up]
  init-central --root DIR --switchboard-dir PATH [--router-dir PATH] [--reuse-built] [--wait]
  up/run    [--central-root DIR] [--claude-proxy-port PORT --claude-token-file PATH]
            [--codex-proxy-port PORT --codex-token-file PATH]
            [--antigravity-profile-home PATH]
  init-root --root DIR [--router-dir PATH]

  --tui-bin-dir DIR  signed app programs with a manifest.json that names their commit
  --config PATH  saved setup for up, run and init-central. --rebuild forces a fresh build
  --features LIST    ${featureNameSchema.options.join(",")}

A preview is one Central, one website and two Macs on this computer's loopback, with test
accounts or none. It never touches the installed Router.`;

const text = { type: "string" } as const;
const flag = { type: "boolean" } as const;
const optionTypes = {
  config: text,
  mac: text,
  "tui-scripts-dir": text,
  "no-reuse-built": flag,
  rebuild: flag,
  "state-dir": text,
  "router-dir": text,
  "switchboard-dir": text,
  "tui-dir": text,
  "tui-bin-dir": text,
  "mac-a-root": text,
  "mac-b-root": text,
  "reuse-built": flag,
  "allow-dirty": flag,
  json: flag,
  evidence: text,
  features: text,
  "skip-tui-walk": flag,
  "tui-walk-cmd": text,
  "keep-up": flag,
  root: text,
  wait: flag,
  "central-root": text,
  "codex-proxy-port": text,
  "codex-token-file": text,
  "claude-proxy-port": text,
  "claude-token-file": text,
  "antigravity-profile-home": text,
  help: { ...flag, short: "h" },
} as const;
type Options = ReturnType<typeof readOptions>["values"];

function readOptions(args: readonly string[]) {
  return parseArgs({ args: [...args], allowPositionals: true, options: optionTypes });
}

const defaultRouterDir =
  existsSync("Cargo.toml") && existsSync("verification/preview/preview.ts")
    ? process.cwd()
    : resolve(import.meta.dirname, "../..");
function say(message: string): void {
  process.stderr.write(`${message}\n`);
}

interface Candidate {
  readonly checkouts: Checkouts;
  readonly binaries: RouterBinaries;
  readonly signInHost: string;
  readonly tui: TuiBuild | undefined;
}

function prepareCandidate(options: Options, stateDirectory: string): Candidate {
  const allowDirty = options["allow-dirty"] === true;
  const website = findWebsite({
    say,
    switchboardDir: resolve(required(options["switchboard-dir"], "switchboard-dir")),
    allowDirty,
  });
  const tuiDir = options["tui-dir"];
  const binDir = options["tui-bin-dir"];
  const tui =
    tuiDir === undefined && binDir === undefined
      ? undefined
      : prepareTui({
          tuiDir: tuiDir === undefined ? undefined : resolve(tuiDir),
          binDir: binDir === undefined ? undefined : resolve(binDir),
          stateDirectory,
          allowDirty,
        });
  const router = buildRouter({
    say,
    routerDir: resolve(options["router-dir"] ?? defaultRouterDir),
    reuseBuilt: options["reuse-built"] === true,
    allowDirty,
  });
  saveBuildReceipt(stateDirectory, router.receipt);
  return {
    checkouts: {
      router: router.checkout,
      website: website.checkout,
      ...(tui === undefined ? {} : { tui: tui.checkout }),
    },
    binaries: router.binaries,
    signInHost: website.signInHost,
    tui,
  };
}

/** Ends the wait when a person stops the command; what was started is then taken down. */
async function untilInterrupted<Value>(work: Promise<Value>): Promise<Value> {
  const stopped = Promise.withResolvers<never>();
  const onSignal = (name: NodeJS.Signals): void => stopped.reject(new Error(`stopped by ${name}`));
  process.once("SIGINT", onSignal);
  process.once("SIGTERM", onSignal);
  try {
    return await Promise.race([work, stopped.promise]);
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
  }
}

async function up(options: Options, requested: string): Promise<ReadyState> {
  const startedAt = new Date(runtimeClock.wallNow()).toISOString();
  const providers = liveProviders(options);
  const root = options["central-root"];
  const warm = root === undefined ? undefined : warmCentralAt(root);
  const centralRoot = warm?.storage;
  const production = snapshotProduction();
  const stateDirectory = createStateDirectory(resolve(requested));
  let candidate: Candidate;
  let ports: PreviewPorts;
  try {
    candidate = prepareCandidate(options, stateDirectory);
    ports = await choosePorts(candidate.tui !== undefined, warm?.signInPort);
    if (centralRoot) lockCentral(centralRoot, stateDirectory);
  } catch (error) {
    removeStateDirectory(stateDirectory);
    throw error;
  }
  const starting: PreviewState = {
    schemaVersion: 1,
    phase: "starting",
    stateDirectory,
    startedAt,
    centralRoot,
    production,
    processes: [],
    ports: [ports.central, ports.signIn, ...ports.proxies, ...ports.tools, ...(ports.app ?? [])],
    checkouts: candidate.checkouts,
    binaries: candidate.binaries,
  };
  let run: PreviewRun;
  try {
    run = new PreviewRun(starting);
  } catch (error) {
    if (centralRoot) unlockCentral(centralRoot, stateDirectory);
    removeStateDirectory(stateDirectory);
    throw error;
  }
  try {
    return await untilInterrupted(
      bringUp(run, {
        warm,
        providers,
        signInHost: candidate.signInHost,
        tui: candidate.tui,
        lastingRoots: { "mac-a": options["mac-a-root"], "mac-b": options["mac-b-root"] },
        ports,
        say,
      }),
    );
  } catch (error) {
    say(`the preview did not start: ${error instanceof Error ? error.message : String(error)}`);
    say("taking down what had started");
    say(renderTeardown(await takeDown(run.stop())));
    throw new Error("preview up failed", { cause: error });
  }
}

function printReady(state: ReadyState, json: boolean): void {
  if (json) {
    process.stdout.write(`${JSON.stringify(reportedState(state), null, 2)}\n`);
    return;
  }
  const directory = state.stateDirectory;
  process.stdout.write(
    [
      "The preview is up.\n",
      renderAddresses(state.addresses),
      `connections to port 19742: ${state.isolation.connectionsToProduction.length}, from ${state.isolation.inspectedProcesses.length} live processes`,
      `state   ${join(directory, "state.json")}`,
      `target  ${join(directory, "target.json")}`,
      `stop    node verification/preview/preview.ts down --state-dir ${directory}\n`,
    ].join("\n"),
  );
}

async function macLinksNow(state: ReadyState): Promise<MacLink[]> {
  const { signInOrigin, organizationId, macs } = state.addresses;
  const storage = state.centralRoot ?? state.stateDirectory;
  const owner = await PreviewOwner.signIn(storage, signInOrigin);
  const link = await CentralLink.open(owner, organizationId);
  try {
    return await readMacLinks(link, macs, state.binaries.codexRouter.path);
  } finally {
    link.close();
  }
}

/** An answer that did not come is shown, not thrown: `status` is for a broken preview too. */
async function describeMacs(
  state: PreviewState,
): Promise<{ label: string; connected: boolean; observed: string }[]> {
  if (state.phase !== "ready") return [];
  try {
    return (await macLinksNow(state)).map(({ mac, connected, observed }) => ({
      label: mac.label,
      connected,
      observed,
    }));
  } catch (error) {
    const observed = error instanceof Error ? error.message : String(error);
    return [{ label: "Both Macs", connected: false, observed }];
  }
}

async function status(options: Options): Promise<boolean> {
  const state = loadState(required(options["state-dir"], "state-dir"));
  const alive = new Set(livingRecords(state.processes).map((record) => record.pid));
  const servers = state.processes.filter((record) => !isChild(record));
  const processes = servers.map((record) => ({ ...record, alive: alive.has(record.pid) }));
  const macs = await describeMacs(state);
  const connections = alive.size === 0 ? [] : connectionsTo(19742, [...alive]);
  const healthy =
    state.phase === "ready" &&
    processes.every((record) => record.alive) &&
    connections.length === 0 &&
    macs.every((mac) => mac.connected);
  const answer = {
    phase: state.phase,
    healthy,
    processes,
    macs,
    connectionsTo19742: connections,
  };
  if (options.json === true) {
    const output = { ...answer, state: reportedState(state) };
    process.stdout.write(`${JSON.stringify(output, null, 2)}\n`);
    return healthy;
  }
  process.stdout.write(
    [
      `${healthy ? "healthy" : "NOT HEALTHY"} (${state.phase})`,
      ...processes.map((one) => `  ${one.alive ? "runs" : "ENDED"}  ${one.role} (${one.pid})`),
      ...macs.map(
        (mac) => `  ${mac.connected ? "linked" : "NOT LINKED"}  ${mac.label}: ${mac.observed}`,
      ),
      `  connections to port 19742: ${connections.length}`,
      ...(state.phase === "ready" ? ["", renderAddresses(state.addresses)] : [""]),
    ].join("\n"),
  );
  return healthy;
}

async function down(options: Options): Promise<TeardownReceipt> {
  const receipt = await takeDown(loadState(required(options["state-dir"], "state-dir")));
  process.stdout.write(
    options.json === true ? `${JSON.stringify(receipt, null, 2)}\n` : renderTeardown(receipt),
  );
  return receipt;
}

function walkTheApp(options: Options, state: ReadyState, evidence: string): WalkReport {
  if (state.addresses.tui === undefined) return walkNotRun("no app configured");
  if (options["skip-tui-walk"] === true) return walkNotRun("--skip-tui-walk was given");
  const command = options["tui-walk-cmd"];
  if (command === undefined) {
    const saved =
      options["tui-scripts-dir"] === undefined
        ? readSettings(configPath(options.config))
        : undefined;
    return automaticWalk(
      state,
      evidence,
      options["tui-scripts-dir"] ?? saved?.tuiScriptsDir,
      options["tui-dir"] ?? saved?.tuiDir ?? state.checkouts.tui?.directory,
    );
  }
  const output = join(evidence, "app-walk.json");
  runWalkCommand(command, state.stateDirectory, output);
  return readJson(output, walkReportSchema);
}

function shellWord(word: string): string {
  return `'${word.replaceAll("'", `'\\''`)}'`;
}

interface CheckResult {
  readonly rows: readonly PreviewRow[];
  readonly walk: WalkReport;
}

async function check(options: Options, state: ReadyState, evidence: string): Promise<CheckResult> {
  const { stateDirectory, addresses, checkouts } = state;
  mkdirSync(evidence, { recursive: true, mode: 0o700 });
  if (options.features === undefined)
    return { rows: await liveChecks(state), walk: walkTheApp(options, state, evidence) };
  const features = join(evidence, "router-features");
  const website = [
    process.execPath,
    import.meta.filename,
    "website-check",
    "--state-dir",
    stateDirectory,
  ];
  runFeatures([
    ...z.array(featureNameSchema).min(1).parse(options.features.split(",")),
    ...flagList({
      "--build-receipt": join(stateDirectory, "build-receipt.json"),
      "--target": join(stateDirectory, "target.json"),
      "--evidence": features,
      "--router-dir": checkouts.router.directory,
      "--switchboard-dir": checkouts.website.directory,
      "--staging-host": "self-hosted-tokio-node",
      "--target-origin": addresses.signInOrigin,
      "--central-origin": addresses.centralOrigin,
      "--switchboard-feature-cmd": `sign-in=${website.map(shellWord).join(" ")}`,
    }),
    ...(options["allow-dirty"] === true ? ["--allow-dirty"] : []),
  ]);
  return {
    rows: [
      ...readJson(join(features, "report.json"), featureReportSchema).rows,
      ...readJson(join(features, "switchboard-report.json"), switchboardPersonReportSchema).rows,
    ],
    walk: walkTheApp(options, state, evidence),
  };
}

/** The website's own smoke check: public keys, a guarded page, a guarded call, the owner's link. */
async function websiteCheck(options: Options): Promise<void> {
  const state = requireReady(loadState(required(options["state-dir"], "state-dir")));
  const { signInOrigin, organizationId } = state.addresses;
  const expectStatus = async (
    path: string,
    expected: number,
    init?: RequestInit,
  ): Promise<Response> => {
    const answer = await fetch(new URL(path, signInOrigin), { redirect: "manual", ...init });
    if (answer.status !== expected)
      throw new Error(`${path} answered ${answer.status}, not ${expected}`);
    process.stdout.write(`${path}: ${answer.status}\n`);
    return answer;
  };
  await expectStatus("/api/auth/jwks", 200);
  const page = await expectStatus("/approvals", 303);
  const target = new URL(page.headers.get("location") ?? "", signInOrigin);
  if (target.pathname !== "/sign-in") throw new Error(`/approvals leads to ${target.pathname}`);
  await expectStatus(`/api/fleet/organizations/${organizationId}/ws/web-token`, 401, {
    method: "POST",
    headers: { origin: signInOrigin, "content-type": "application/json" },
    body: "{}",
  });
  for (const { mac, connected, observed } of await macLinksNow(state)) {
    if (!connected) throw new Error(`${mac.label} is not linked: ${observed}`);
    process.stdout.write(`${mac.label}: ${observed}\n`);
  }
}

function requireReady(state: PreviewState): ReadyState {
  if (state.phase !== "ready") throw new Error("this preview is not up");
  return state;
}

function report(
  state: ReadyState,
  evidence: string,
  { rows, walk }: CheckResult,
  teardown?: TeardownReceipt,
): boolean {
  const built = buildReport({
    requiredChecks: requiredChecksForCheckouts(state.checkouts),
    state,
    rows,
    walk,
    createdAt: new Date(runtimeClock.wallNow()).toISOString(),
    ...(teardown === undefined ? {} : { teardown }),
  });
  process.stdout.write(renderPreviewReport(built));
  say(`report: ${writeReport(evidence, built)}`);
  if (built.missingRequired.length)
    say("Required checks did not run: " + built.missingRequired.join(", "));
  return reportSucceeded(built);
}

function requireFreshEvidence(requested: string): string {
  const evidence = resolve(requested);
  if (existsSync(join(evidence, "preview-report.json")))
    throw new Error("use a fresh --evidence folder");
  return evidence;
}

async function runAll(options: Options): Promise<boolean> {
  const name = `/private/tmp/sb-preview-${requestIdentity().slice(-8)}`;
  const directory = options["state-dir"] ?? name;
  // Beside the state, which `down` removes.
  const evidence = requireFreshEvidence(options.evidence ?? `${name}-evidence`);
  let state = await up(options, directory);
  printReady(state, false);
  let result: CheckResult;
  try {
    result = await check(options, state, evidence);
    state = requireReady(loadState(state.stateDirectory));
  } catch (error) {
    if (options["keep-up"] !== true)
      say(renderTeardown(await takeDown(loadState(state.stateDirectory))));
    throw error;
  }
  if (options["keep-up"] === true) return report(state, evidence, result);
  return report(state, evidence, result, await takeDown(state));
}

async function main(args: readonly string[]): Promise<boolean> {
  const { values: cli, positionals } = readOptions(args);
  const [command, ...rest] = positionals;
  if (cli.help === true || command === undefined || rest.length > 0) {
    process.stdout.write(`${USAGE}\n`);
    return cli.help === true;
  }
  const values: Options = ["up", "run", "init-central"].includes(command)
    ? withSettings(cli, readSettings(configPath(cli.config)))
    : cli;
  switch (command) {
    case "setup":
      process.stdout.write(
        `Saved ${saveSettings(values)}\nReady. Run from any checkout: node verification/preview/preview.ts run\n`,
      );
      return true;
    case "restart-mac":
      process.stdout.write(
        (await restartMac(
          requireReady(loadState(required(values["state-dir"], "state-dir"))),
          macNameSchema.parse(values.mac ?? "mac-a"),
        )) + "\n",
      );
      return true;
    case "up":
      printReady(
        await up(values, required(values["state-dir"], "state-dir")),
        values.json === true,
      );
      return true;
    case "status":
      return status(values);
    case "check": {
      const state = requireReady(loadState(required(values["state-dir"], "state-dir")));
      const evidence = requireFreshEvidence(required(values.evidence, "evidence"));
      if (dirname(evidence).startsWith(state.stateDirectory))
        throw new Error("--evidence must lie outside --state-dir, which `down` removes");
      const result = await check(values, state, evidence);
      return report(requireReady(loadState(state.stateDirectory)), evidence, result);
    }
    case "down":
      return teardownSucceeded(await down(values));
    case "run":
      return runAll(values);
    case "init-central": {
      const root = newCentralRoot(required(values.root ?? values["central-root"], "root"));
      const candidate = prepareCandidate(values, root);
      const controller = new AbortController();
      const stop = (): void => controller.abort();
      process.once("SIGINT", stop);
      process.once("SIGTERM", stop);
      try {
        process.stdout.write(
          await initializeCentral(
            root,
            candidate.binaries.codexRouter.path,
            candidate.signInHost,
            values.wait === true,
            controller.signal,
          ),
        );
      } finally {
        process.off("SIGINT", stop);
        process.off("SIGTERM", stop);
      }
      return true;
    }
    case "init-root": {
      const made = initializeRoot(resolve(required(values.root, "root")));
      const routerDir = resolve(values["router-dir"] ?? defaultRouterDir);
      process.stdout.write(signInInstructions(made, routerDir));
      return true;
    }
    case "website-check":
      await websiteCheck(values);
      return true;
    default:
      throw new Error(`unknown command ${command}\n${USAGE}`);
  }
}

if (import.meta.main) {
  try {
    process.exitCode = (await main(process.argv.slice(2))) ? 0 : 1;
  } catch (error) {
    say(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
