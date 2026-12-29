import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { requestIdentity } from "../clients/request-identity.ts";
import { findString } from "../observations/features/board.ts";
import { lastJsonLine } from "../observations/features/router-cli.ts";
import { targetSchema } from "../observations/features/target.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import {
  featureTarget,
  installedCodexRelease,
  macEnvironment,
  prepareMac,
  realOwnerHome,
  type MacPlan,
} from "./preview-accounts.ts";
import type { warmCentralAt } from "./preview-central-root.ts";
import { configureProviders, type LiveProviders } from "./preview-providers.ts";
import { requireSigned } from "./preview-build.ts";
import {
  approveDeviceCode,
  approveSessionAdmission,
  type CentralLink,
  createOwnerWorkspace,
  listOrganizationMachines,
  millisecondsUntilTickets,
  readSigningKeys,
  PreviewOwner,
  createWorkspace,
  startServers,
  type OwnerAndWorkspace,
} from "./preview-central-signin.ts";
import {
  awaitFrom,
  connectionsTo,
  descendantsOf,
  launchProcess,
  livingRecords,
  reservePorts,
  saveState,
} from "./preview-down.ts";
import {
  launcherEventSchema,
  type Addresses,
  type IsolationProof,
  type LauncherEvent,
  type MacAddress,
  type PreviewState,
  type ReadyState,
} from "./preview-schemas.ts";
import { startTui, type TuiBuild } from "./preview-tui.ts";

const macReadySeconds = 150;
const deviceCodeSeconds = 60;

/** Command-line flags in the order they are written. */
export function flagList(flags: Readonly<Record<string, string>>): string[] {
  return Object.entries(flags).flat();
}

/** Runs one signed command of the Router under test and returns what it says. */
function routerText(
  executable: string,
  args: readonly string[],
  environment: NodeJS.ProcessEnv,
  directory: string,
): string {
  const result = spawnSync(requireSigned(executable), args, {
    cwd: directory,
    env: environment,
    encoding: "utf8",
    timeout: 90_000,
  });
  if (result.error) throw result.error;
  if (result.status !== 0)
    throw new Error(
      `${args.slice(0, 2).join(" ")} exited ${result.status}: ${result.stderr.trim()} ${result.stdout.trim()}`,
    );
  return result.stdout;
}

function askRouter(...command: Parameters<typeof routerText>): unknown {
  return lastJsonLine(routerText(...command));
}

export function launcherEvents(output: string): LauncherEvent[] {
  return output
    .split("\n")
    .slice(0, -1)
    .filter((line) => line.startsWith("{"))
    .map((line) => launcherEventSchema.parse(JSON.parse(line)));
}

/** Everything `up` knows while it works; every change is on disk before the next step. */
export class PreviewRun {
  state: PreviewState;
  #stopped = false;

  constructor(state: PreviewState) {
    this.state = state;
    saveState(state);
  }

  /** From here on the run is being taken down, though an unfinished start may still go on. */
  stop(): PreviewState {
    this.#stopped = true;
    return this.state;
  }

  requireGoing(): void {
    if (this.#stopped) throw new Error("the run is being taken down");
  }

  readonly record = (started: PreviewState["processes"][number]): void => {
    if (this.#stopped) {
      // The teardown has already looked; nobody else would end this one.
      process.kill(started.pid, "SIGKILL");
      throw new Error(`${started.role} was started too late`);
    }
    this.state = { ...this.state, processes: [...this.state.processes, started] };
    saveState(this.state);
  };

  finish(addresses: Addresses, isolation: IsolationProof): ReadyState {
    const ready: ReadyState = {
      ...this.state,
      phase: "ready",
      readyAt:
        this.state.phase === "ready"
          ? this.state.readyAt
          : new Date(runtimeClock.wallNow()).toISOString(),
      addresses,
      isolation,
    };
    this.state = ready;
    saveState(ready);
    return ready;
  }
}

interface MacStart {
  readonly run: PreviewRun;
  readonly plan:
    | (MacPlan & Pick<MacAddress, "codexProxy">)
    | (MacAddress & { appServerSocket: string });
  readonly signInOrigin: string;
  readonly centralLinkOrigin: string;
  readonly organizationId: string;
  readonly approval?: { workspaceId: string; owner: PreviewOwner };
}

/** A fresh start needs device approval. Resume uses the same command and the existing enrollment. */
export async function startMac(start: MacStart): Promise<MacAddress> {
  const { run, plan } = start;
  const { stateDirectory, binaries } = run.state;
  const log = join(stateDirectory, `${plan.name}.log`);
  const resume = !start.approval;
  const suffix = resume ? "-resume-" + runtimeClock.wallNow() : "";
  const output = join(stateDirectory, `${plan.name}${suffix}.events`);
  const host = await launchProcess({
    role: plan.label,
    command: [
      binaries.previewRouterHost.path,
      ...(resume ? ["--resume"] : []),
      ...flagList({
        "--router-root": plan.routerRoot,
        "--real-owner-home": realOwnerHome(),
        "--router-binary": binaries.codexRouter.path,
        "--codex-home": plan.codexHome,
        "--app-server-socket": plan.appServerSocket,
        "--port": String(plan.proxyPort),
        ...(plan.codexProxy
          ? {
              "--codex-proxy-port": String(plan.codexProxy.port),
              "--codex-token-file": plan.codexProxy.tokenFile,
            }
          : {}),
        "--mcp-bind": `127.0.0.1:${plan.mcpPort}`,
        "--sign-in-origin": start.signInOrigin,
        "--central-link-origin": start.centralLinkOrigin,
        "--organization-id": start.organizationId,
        "--machine-label": plan.label,
      }),
    ],
    environment: macEnvironment(plan),
    directory: plan.folder,
    log,
    output,
    resumeLog: resume,
  });
  run.record(host);
  const event = <Name extends LauncherEvent["event"]>(
    name: Name,
    seconds: number,
  ): Promise<Extract<LauncherEvent, { event: Name }>> =>
    awaitFrom({ process: host, log }, `${plan.label} says ${name}`, seconds, () =>
      launcherEvents(readFileSync(output, "utf8")).find(
        (one): one is Extract<LauncherEvent, { event: Name }> => one.event === name,
      ),
    );
  if (start.approval) {
    const code = await event("deviceCode", deviceCodeSeconds);
    await approveDeviceCode(start.approval.owner, code.userCode, start.approval.workspaceId);
  }
  const ready = await event("ready", macReadySeconds);
  return {
    name: plan.name,
    label: plan.label,
    accounts: plan.accounts,
    machineId: ready.machineId,
    serviceId: ready.serviceId,
    proxyPort: ready.routerPort,
    codexProxy: plan.codexProxy,
    mcpPort: ready.mcpPort,
    routerRoot: plan.routerRoot,
    home: plan.home,
    codexHome: plan.codexHome,
    serviceDirectory: join(plan.routerRoot, "agent-communication"),
    folder: plan.folder,
  };
}

const pendingSchema = z.looseObject({ approvalId: z.uuidv7() });
const admittedSchema = z.looseObject({ centralSessionId: z.uuidv7() });

/** Admits this run's own chat, as a person would admit one that they opened. */
async function admitCaller(
  run: PreviewRun,
  plan: MacPlan,
  { link, workspaceId }: OwnerAndWorkspace,
): Promise<string> {
  const sessionId = requestIdentity();
  const admit = (...extra: string[]): unknown =>
    askRouter(
      run.state.binaries.codexRouter.path,
      [
        "session",
        "admit",
        ...flagList({
          "--workspace": workspaceId,
          "--session": sessionId,
          "--harness": "claude",
          "--router-root": plan.routerRoot,
        }),
        "--json",
        ...extra,
      ],
      macEnvironment(plan),
      plan.folder,
    );
  const { approvalId } = pendingSchema.parse(admit());
  await approveSessionAdmission(link, approvalId);
  const end = runtimeClock.monotonicNow() + 30_000;
  for (;;) {
    try {
      // The Host may finish the admission by itself; both ways end in the same answer.
      admittedSchema.parse(admit("--approval-id", approvalId));
      return sessionId;
    } catch (error) {
      if (admittedSchema.safeParse(tryAnswer(admit)).success) return sessionId;
      if (runtimeClock.monotonicNow() >= end) throw error;
      await runtimeClock.delay(500);
    }
  }
}

function tryAnswer(ask: () => unknown): unknown {
  try {
    return ask();
  } catch {
    return undefined;
  }
}

function createArea(
  run: PreviewRun,
  plan: MacPlan,
  workspaceId: string,
  callerSessionId: string,
): string {
  const answer = askRouter(
    run.state.binaries.agentCollaboration.path,
    [
      "area",
      "create",
      ...flagList({
        "--workspace-id": workspaceId,
        "--name": "Preview",
        "--description": "Checks of one preview run",
        "--service-directory": join(plan.routerRoot, "agent-communication"),
      }),
      "--json",
    ],
    { ...macEnvironment(plan), SWITCHBOARD_SESSION_ID: callerSessionId },
    plan.folder,
  );
  const areaId = findString(answer, "areaId") ?? findString(answer, "id");
  if (areaId === undefined) throw new Error("the new board area has no id");
  return areaId;
}

export interface MacLink {
  readonly mac: MacAddress;
  readonly connected: boolean;
  readonly observed: string;
}

/**
 * Whether each Mac is linked to Central, from both ends. Central lists the machine and its
 * enrollment, but answers `unknown` for the presence of every machine; so the running Host of that
 * Mac says whether Central accepted its link. Central's own `offline` would still count.
 */
export async function readMacLinks(
  link: CentralLink,
  macs: readonly MacAddress[],
  codexRouter: string,
): Promise<MacLink[]> {
  const machines = await listOrganizationMachines(link);
  return macs.map((mac) => {
    const listed = machines.find((machine) => machine.machineId === mac.machineId);
    const [host = ""] = routerText(
      codexRouter,
      ["enrollment", "status", "--router-root", mac.routerRoot],
      macEnvironment(mac),
      mac.folder,
    ).split("\n");
    const presence = listed?.presence.kind ?? "absent";
    return {
      mac,
      connected: listed !== undefined && presence !== "offline" && host === "enrolled, connected",
      observed: `Central lists it as ${listed === undefined ? "absent" : "active"} (presence ${presence}), its Host says "${host}"`,
    };
  });
}

/** Short steps, so a person who stops the command does not wait for the rest. */
async function waitForTickets(
  run: PreviewRun,
  link: CentralLink,
  say: (message: string) => void,
): Promise<void> {
  const wait = millisecondsUntilTickets(await readSigningKeys(link));
  if (wait === 0) return;
  say(
    `Central's new signing key may sign in ${Math.ceil(wait / 1000)} s; the app cannot read a session before`,
  );
  const end = runtimeClock.monotonicNow() + wait;
  for (let left = wait; left > 0; left = end - runtimeClock.monotonicNow()) {
    run.requireGoing();
    await runtimeClock.delay(Math.min(left, 1_000));
  }
}

export async function requireConnected(
  link: CentralLink,
  macs: readonly MacAddress[],
  codexRouter: string,
): Promise<void> {
  for (const { mac, connected, observed } of await readMacLinks(link, macs, codexRouter))
    if (!connected) throw new Error(`${mac.label} is not linked: ${observed}`);
}

/** Looks at every live process of this run for a connection to the production Router. */
function proveIsolation(run: PreviewRun, plans: readonly MacPlan[]): IsolationProof {
  for (const child of descendantsOf(run.state.processes)) run.record(child);
  const inspectedProcesses = livingRecords(run.state.processes).map((record) => record.pid);
  const connectionsToProduction = connectionsTo(19742, inspectedProcesses);
  if (connectionsToProduction.length > 0)
    throw new Error(`a preview process is on port 19742:\n${connectionsToProduction.join("\n")}`);
  return {
    scannedConfigurations: plans.flatMap((plan) => plan.configurations),
    inspectedProcesses,
    connectionsToProduction,
  };
}

export interface PreviewPorts {
  readonly central: number;
  readonly signIn: number;
  readonly proxies: readonly [number, number];
  readonly tools: readonly [number, number];
  readonly app: readonly [number, number] | undefined;
}

export async function choosePorts(
  withApp: boolean,
  fixedSignInPort?: number,
): Promise<PreviewPorts> {
  const ports = await reservePorts(withApp ? 8 : 6, fixedSignInPort);
  const [
    signIn = 0,
    central = 0,
    proxyA = 0,
    toolsA = 0,
    proxyB = 0,
    toolsB = 0,
    one = 0,
    two = 0,
  ] = ports;
  return {
    central,
    signIn,
    proxies: [proxyA, proxyB],
    tools: [toolsA, toolsB],
    app: withApp ? [one, two] : undefined,
  };
}

/** Waits for every start, so nothing is still being spawned when a failure is cleaned up. */
async function bothOf<Value>(
  starts: readonly [Promise<Value>, Promise<Value>],
): Promise<[Value, Value]> {
  const [one, other] = await Promise.allSettled(starts);
  if (one.status === "rejected") throw one.reason;
  if (other.status === "rejected") throw other.reason;
  return [one.value, other.value];
}

/** What the build found and made: the programs that the stack starts. */
export interface StackRequest {
  readonly warm: ReturnType<typeof warmCentralAt> | undefined;
  readonly providers: LiveProviders;
  readonly signInHost: string;
  readonly tui: TuiBuild | undefined;
  readonly lastingRoots: Readonly<Record<"mac-a" | "mac-b", string | undefined>>;
  readonly ports: PreviewPorts;
  readonly say: (message: string) => void;
}

function preparePlans(run: PreviewRun, request: StackRequest): readonly [MacPlan, MacPlan] {
  const { stateDirectory, binaries } = run.state;
  const { ports } = request;
  const codexRelease = installedCodexRelease();
  const plan = (name: "mac-a" | "mac-b", index: 0 | 1): MacPlan =>
    prepareMac({
      name,
      stateDirectory,
      lastingRoot: request.lastingRoots[name],
      proxyPort: ports.proxies[index],
      mcpPort: ports.tools[index],
      codexRelease,
    });
  const first = configureProviders(plan("mac-a", 0), stateDirectory, request.providers);
  const plans = [first, plan("mac-b", 1)] as const;
  if (request.providers.profile) {
    try {
      routerText(
        binaries.codexRouter.path,
        [
          "account",
          "antigravity",
          "add",
          "--router-root",
          first.routerRoot,
          "--label",
          "preview-agy",
          "--profile-home",
          request.providers.profile,
        ],
        macEnvironment(first),
        first.folder,
      );
    } catch (error) {
      if (
        first.accounts.kind !== "lasting" ||
        !(error instanceof Error && error.message.includes("already registered"))
      )
        throw error;
    }
  }
  return plans;
}

/** Starts everything in order. The caller takes down what `run` recorded when this fails. */
export async function bringUp(run: PreviewRun, request: StackRequest): Promise<ReadyState> {
  const { ports, say } = request;
  const { stateDirectory, binaries } = run.state;
  const plans = preparePlans(run, request);
  const { warm } = request;
  const storage = warm?.storage;
  say("starting Central and the website");
  const origins = await startServers(
    {
      stateDirectory,
      ...warm,
      centralPort: ports.central,
      signInPort: ports.signIn,
      codexRouter: binaries.codexRouter.path,
      signInHost: request.signInHost,
      environment: macEnvironment(plans[0]),
    },
    run.record,
  );
  const owned = warm
    ? await createWorkspace(
        await PreviewOwner.signIn(warm.storage, origins.signIn),
        warm.organizationId,
        `Preview ${requestIdentity()}`,
      )
    : await createOwnerWorkspace(stateDirectory, origins);
  const { owner, link, workspaceId } = owned;
  try {
    say("starting two Macs and approving them");
    const { codex } = request.providers;
    const start = (mac: MacPlan): Promise<MacAddress> =>
      startMac({
        run,
        plan:
          mac.name === "mac-a" && codex
            ? { ...mac, codexProxy: { port: codex.port, tokenFile: codex.token } }
            : mac,
        signInOrigin: origins.signIn,
        centralLinkOrigin: origins.centralLink,
        organizationId: link.organizationId,
        approval: { workspaceId, owner },
      });
    const macs = await bothOf([start(plans[0]), start(plans[1])]);
    const callerSessionId = await admitCaller(run, plans[0], owned);
    const otherCallerSessionId = await admitCaller(run, plans[1], owned);
    const areaId = createArea(run, plans[0], workspaceId, callerSessionId);
    await requireConnected(link, macs, binaries.codexRouter.path);
    if (request.tui !== undefined) await waitForTickets(run, link, say);
    const tui =
      request.tui === undefined || ports.app === undefined
        ? undefined
        : await startTui({
            stateDirectory,
            ...(storage ? { centralRoot: storage } : {}),
            build: request.tui,
            mac: macs[0],
            signInOrigin: origins.signIn,
            organizationId: link.organizationId,
            personId: owner.personId,
            workspaceId,
            personLinkPort: ports.app[0],
            routerPort: ports.app[1],
            environment: macEnvironment(plans[0]),
            record: run.record,
          });
    const addresses: Addresses = {
      centralOrigin: origins.central,
      centralLinkOrigin: origins.centralLink,
      signInOrigin: origins.signIn,
      organizationId: link.organizationId,
      ownerPersonId: owner.personId,
      workspaceId,
      areaId,
      callerSessionId,
      otherCallerSessionId,
      liveCodex: !!codex,
      liveClaude: !!request.providers.claude,
      liveAntigravity: !!request.providers.profile,
      macs,
      ...(tui === undefined ? {} : { tui }),
    };
    const target = targetSchema.parse(featureTarget(addresses, binaries.agentCollaboration.path));
    writeFileSync(join(stateDirectory, "target.json"), `${JSON.stringify(target, null, 2)}\n`, {
      mode: 0o600,
    });
    return run.finish(addresses, proveIsolation(run, plans));
  } finally {
    link.close();
  }
}

/** Runs a walk that somebody else wrote. It gets the state and says where it wrote its rows. */
export function runWalkCommand(command: string, stateDirectory: string, output: string): void {
  const result = spawnSync("/bin/sh", ["-c", command], {
    stdio: "inherit",
    env: {
      ...process.env,
      PREVIEW_STATE_FILE: join(stateDirectory, "state.json"),
      PREVIEW_WALK_OUTPUT: output,
    },
  });
  if (result.error) throw result.error;
  if (!existsSync(output))
    throw new Error(`the walk ended with ${result.status} and wrote no ${output}`);
}

export async function withInterruptSignal<Value>(
  work: (signal: AbortSignal) => Promise<Value>,
): Promise<Value> {
  const controller = new AbortController();
  const stopped = Promise.withResolvers<never>();
  const onSignal = (name: NodeJS.Signals): void => {
    const error = new Error(`stopped by ${name}`);
    stopped.reject(error);
    controller.abort(error);
  };
  process.once("SIGINT", onSignal);
  process.once("SIGTERM", onSignal);
  try {
    return await Promise.race([stopped.promise, work(controller.signal)]);
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
  }
}
