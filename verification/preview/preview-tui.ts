import { timingSafeEqual } from "node:crypto";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { connect, createServer as createTcpServer } from "node:net";
import { join, resolve } from "node:path";
import { z } from "zod";
import { WebSocket, WebSocketServer } from "ws";
import { requestIdentity } from "../clients/request-identity.ts";
import { decodeAuthoredJson } from "../exact-json.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { checked, checkout, type RunCommand } from "../release/candidate-binaries.ts";
import { commitSchema, readJson } from "../release/release-schemas.ts";
import { runBuildCommand, signedBinary, trackedStatus } from "./preview-build.ts";
import { PreviewOwner } from "./preview-central-signin.ts";
import { awaitFrom, launchProcess } from "./preview-down.ts";
import type { Binary, Checkout, MacAddress, ProcessRecord, TuiAddress } from "./preview-schemas.ts";

/** The app's own programs. The relay hands the UI its socket the way the launcher does. */
const tuiPrograms = [
  "agentstudio-daemon",
  "agentstudio-gateway",
  "agstui",
  "agstui-ui",
  "fixture-relay",
] as const;
type TuiProgram = (typeof tuiPrograms)[number];
const expectedAppIdentifiers: Record<TuiProgram, readonly string[]> = {
  agstui: ["dev.shravansunder.agstui.debug", "dev.shravansunder.agstui"],
  "agstui-ui": ["dev.shravansunder.agstui-ui.debug", "dev.shravansunder.agstui-ui"],
  "agentstudio-daemon": [
    "dev.shravansunder.agentstudio-daemon.debug",
    "dev.shravansunder.agentstudio-daemon",
  ],
  "agentstudio-gateway": [
    "dev.shravansunder.agentstudio-gateway.debug",
    "dev.shravansunder.agentstudio-gateway",
  ],
  "fixture-relay": ["dev.shravansunder.test.fixture-relay"],
};
/** Programs a person runs: the hardened runtime must grant them nothing extra. */
const withoutEntitlements: readonly TuiProgram[] = ["agstui", "agstui-ui"];
const readySeconds = 40;
const peerRecordHours = 12;

export interface TuiBuild {
  readonly checkout: Checkout;
  readonly binaries: Readonly<Record<TuiProgram, Binary>>;
}

/** Refuses a person's program that asks macOS for more than it needs. */
export function requireNoEntitlements(executable: string, run: RunCommand = runBuildCommand): void {
  const plist = checked(
    "codesign",
    run("/", "/usr/bin/codesign", ["-d", "--entitlements", "-", "--xml", executable]),
  );
  if (/<key>/u.test(plist)) throw new Error(`${executable} carries entitlements`);
}

const stagedManifest = z.looseObject({ commit: commitSchema });

/** Prebuilt programs must say which commit they are, and it must be the checkout's. */
export function manifestCheckout(directory: string, commit?: string): Checkout {
  const manifest = readJson(join(directory, "manifest.json"), stagedManifest);
  if (commit !== undefined && manifest.commit !== commit)
    throw new Error(`${directory} was built from ${manifest.commit}, not from ${commit}`);
  return {
    directory,
    commit: manifest.commit,
    dirty: false,
    note: "prebuilt signed binaries from manifest",
  };
}

/** Builds as the app's own staging does: debug, with the peer and bearer files a preview needs. */
function buildPrograms(tuiDir: string, out: string, run: RunCommand): void {
  if (process.env["OPENTUI_LIB_DIR"] === undefined)
    throw new Error("building the app needs OPENTUI_LIB_DIR; or pass --tui-bin-dir");
  const staged = ["--features", "staged-authority,staged-bearer-file"];
  const debug = join(tuiDir, "target", "debug");
  const builds: readonly (readonly [
    readonly string[],
    readonly (readonly [string, TuiProgram])[],
  ])[] = [
    [
      ["-p", "agentstudio-daemon", ...staged],
      [[join(debug, "agentstudio-daemon"), "agentstudio-daemon"]],
    ],
    [
      [
        "-p",
        "agentstudio-gateway",
        ...staged,
        "--bin",
        "agentstudio-gateway",
        "--example",
        "fixture_relay",
      ],
      [
        [join(debug, "agentstudio-gateway"), "agentstudio-gateway"],
        [join(debug, "examples", "fixture_relay"), "fixture-relay"],
      ],
    ],
    [["-p", "agstui-launcher", "--bin", "agstui"], [[join(debug, "agstui"), "agstui"]]],
    [
      ["--manifest-path", "ui-rs/Cargo.toml", "-p", "agstui-native-ui", "--bin", "agstui-ui"],
      [[join(tuiDir, "ui-rs", "target", "debug", "agstui-ui"), "agstui-ui"]],
    ],
  ];
  mkdirSync(out, { recursive: true, mode: 0o700 });
  for (const [selection, products] of builds) {
    checked("app build", run(tuiDir, "cargo", ["build", "--locked", ...selection]));
    for (const [built, name] of products) {
      copyFileSync(built, join(out, name));
      chmodSync(join(out, name), 0o700);
    }
  }
  const all = tuiPrograms.map((name) => join(out, name));
  checked(
    "app signing",
    run(tuiDir, "scripts/tooling/cargo_debug_signing_runner.sh", ["--sign-only", ...all]),
  );
}

export function prepareTui(options: {
  readonly tuiDir: string | undefined;
  readonly binDir: string | undefined;
  readonly stateDirectory: string;
  readonly allowDirty: boolean;
  readonly run?: RunCommand;
}): TuiBuild {
  const { tuiDir, binDir, stateDirectory, allowDirty, run = runBuildCommand } = options;
  const directory = binDir ?? join(stateDirectory, "tui-bin");
  if (tuiDir === undefined && binDir === undefined) throw new Error("missing app directory");
  const source =
    tuiDir === undefined ? manifestCheckout(directory) : checkout(tuiDir, trackedStatus(run));
  const { commit, dirty } = source;
  if (dirty && !allowDirty)
    throw new Error("the app checkout has uncommitted changes; pass --allow-dirty");
  if (tuiDir !== undefined) {
    if (binDir === undefined) buildPrograms(tuiDir, directory, run);
    else manifestCheckout(directory, commit);
  }
  const program = (name: TuiProgram): Binary => {
    const binary = signedBinary(join(directory, name), expectedAppIdentifiers[name]);
    if (withoutEntitlements.includes(name)) requireNoEntitlements(binary.path, run);
    return binary;
  };
  return {
    checkout: {
      directory: tuiDir ?? directory,
      ...("note" in source && typeof source.note === "string" ? { note: source.note } : {}),
      commit,
      dirty,
      ...(binDir !== undefined && dirty ? { note: "prebuilt from the commit alone" } : {}),
    },
    binaries: {
      "agentstudio-daemon": program("agentstudio-daemon"),
      "agentstudio-gateway": program("agentstudio-gateway"),
      agstui: program("agstui"),
      "agstui-ui": program("agstui-ui"),
      "fixture-relay": program("fixture-relay"),
    },
  };
}

const bridgeConfigSchema = z.strictObject({
  bearerFiles: z.strictObject({ daemon: z.string(), gateway: z.string() }),
  stateDirectory: z.string(),
  signInOrigin: z.url(),
  organizationId: z.uuidv7(),
  personLinkPort: z.int(),
  routerPort: z.int(),
  controlSocket: z.string(),
});
type BridgeConfig = z.infer<typeof bridgeConfigSchema>;

/**
 * The daemon is ready once Central has opened its ticket feed. A Central without a ticket signing
 * key refuses that for good, so waiting longer would only hide the reason.
 */
export function daemonIsReady(log: string): boolean {
  if (log.includes("daemon-central-authority-lost reason=unavailable"))
    throw new Error(
      "Central refused the app's ticket feed: this `codex-router central serve` has no ticket signing key, so the app cannot read any session",
    );
  return log.includes("daemon-ready addr=") && log.includes("daemon-central-authority-ready");
}

export interface TuiRequest {
  readonly centralRoot?: string;
  readonly stateDirectory: string;
  readonly build: TuiBuild;
  readonly mac: MacAddress;
  readonly signInOrigin: string;
  readonly organizationId: string;
  readonly personId: string;
  readonly workspaceId: string;
  readonly personLinkPort: number;
  readonly routerPort: number;
  readonly environment: NodeJS.ProcessEnv;
  readonly record: (process: ProcessRecord) => void;
}

const daemonPeerSchema = z.looseObject({
  address: z.string(),
  public_key_base64: z.string().min(1),
  machine_id: z.uuidv7(),
  organization_id: z.uuidv7(),
});

function personLinkUrl(config: { organizationId: string; personLinkPort: number }): string {
  return `ws://127.0.0.1:${config.personLinkPort}/v1/organizations/${config.organizationId}/ws/cli`;
}

function writeConfig(file: string, value: unknown): string {
  writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600, flag: "wx" });
  return file;
}

/** The daemon and the gateway each present a name of their own; the bridge brings the person. */
type BridgeRole = keyof BridgeConfig["bearerFiles"];

function createBearer(file: string, name: BridgeRole): string {
  const token = `preview-${name}-${requestIdentity()}`;
  writeFileSync(file, token + "\n", { mode: 0o600, flag: "wx" });
  return token;
}

function writeBearer(files: BridgeConfig["bearerFiles"], name: BridgeRole): string {
  return createBearer(files[name], name);
}

export function replenishBearer(file: string, name: BridgeRole): string {
  const temporary = `${file}.${requestIdentity()}.tmp`;
  const token = createBearer(temporary, name);
  renameSync(temporary, file);
  return token;
}

export function matchBridgeBearer(
  protocolsHeader: string,
  expected: Readonly<Record<BridgeRole, string>>,
): BridgeRole | undefined {
  const entry = protocolsHeader
    .split(",")
    .map((value) => value.trim())
    .find((value) => value.startsWith("bearer."));
  const token = entry?.slice("bearer.".length);
  if (!token) return undefined;
  const offered = Buffer.from(token);
  for (const role of ["daemon", "gateway"] as const) {
    const active = Buffer.from(expected[role]);
    if (active.length === offered.length && timingSafeEqual(active, offered)) return role;
  }
  return undefined;
}

/** Starts the app's daemon and gateway as this run's own processes, never as LaunchAgents. */
export async function startTui(request: TuiRequest): Promise<TuiAddress> {
  const { mac, build } = request;
  const folder = join(request.stateDirectory, "tui");
  const uiHome = join(folder, "ui-home");
  mkdirSync(uiHome, { recursive: true, mode: 0o700 });
  const start = async (
    name: string,
    command: readonly [string, ...string[]],
    ready: (log: string) => boolean,
  ): Promise<void> => {
    const log = join(folder, `${name}.log`);
    const started = await launchProcess({
      role: `app ${name}`,
      command,
      environment: request.environment,
      directory: folder,
      log,
    });
    request.record(started);
    await awaitFrom({ process: started, log }, `the app's ${name} is ready`, readySeconds, () =>
      existsSync(log) && ready(readFileSync(log, "utf8")) ? true : undefined,
    );
  };
  const bearerFiles = {
    daemon: join(folder, "daemon.bearer"),
    gateway: join(folder, "gateway.bearer"),
  };
  writeBearer(bearerFiles, "daemon");
  writeBearer(bearerFiles, "gateway");
  const bridge = writeConfig(join(folder, "bridge.json"), {
    bearerFiles,
    stateDirectory: request.centralRoot ?? request.stateDirectory,
    signInOrigin: request.signInOrigin,
    organizationId: request.organizationId,
    personLinkPort: request.personLinkPort,
    routerPort: request.routerPort,
    controlSocket: join(mac.serviceDirectory, "control.sock"),
  } satisfies BridgeConfig);
  await start("bridge", [process.execPath, import.meta.filename, bridge], (log) =>
    log.includes("bridge-ready"),
  );
  const peerFile = join(folder, "daemon-peer.json");
  const daemon = writeConfig(join(folder, "daemon.json"), {
    bind: "127.0.0.1:0",
    router: `127.0.0.1:${request.routerPort}`,
    machine_id: mac.machineId,
    organization_id: request.organizationId,
    serving_generation: 1,
    peer_public_key_out: peerFile,
    central_person_authority_link: {
      url: personLinkUrl(request),
      person_id: request.personId,
      bearer_file: bearerFiles.daemon,
    },
    session_log_path: join(mac.serviceDirectory, "session-log.sqlite"),
  });
  await start(
    "daemon",
    [build.binaries["agentstudio-daemon"].path, "--config", daemon],
    (log) => daemonIsReady(log) && existsSync(peerFile),
  );
  const gatewaySocket = join(folder, "gateway.sock");
  const gateway = writeConfig(join(folder, "gateway.json"), {
    socket: gatewaySocket,
    endpoint: { service_id: mac.serviceId, endpoint_id: "claude-local" },
    extra_endpoints: ["antigravity-local", "codex-local"],
    peer_auth: "staged_uid_only",
    machine_id: mac.machineId,
    peer: peerRecord(daemonPeerSchema.parse(decodeAuthoredJson(readFileSync(peerFile, "utf8")))),
    central_person_link: {
      url: personLinkUrl(request),
      bearer_file: bearerFiles.gateway,
      workspace_ids: [request.workspaceId],
    },
  });
  await start(
    "gateway",
    [build.binaries["agentstudio-gateway"].path, "--remote-link", gateway],
    (log) => log.includes(`gateway-ready socket=${gatewaySocket}`),
  );
  const { "fixture-relay": relay, "agstui-ui": ui } = build.binaries;
  return {
    gatewaySocket,
    uiHome,
    launchCommand: `${relay.path} ${gatewaySocket} ${ui.path} ${uiHome}`,
    binaries: { ...build.binaries },
  };
}

function peerRecord(peer: z.infer<typeof daemonPeerSchema>): Record<string, unknown> {
  return {
    address: peer.address,
    public_key_base64: peer.public_key_base64,
    identity_key_id: requestIdentity(),
    generation: 1,
    machine_id: peer.machine_id,
    organization_id: peer.organization_id,
    not_after_unix_ms: runtimeClock.wallNow() + peerRecordHours * 3_600_000,
  };
}

/**
 * Two loopback bridges that live as long as the app does. One gives the daemon the Router's
 * private socket as a TCP address. The other answers `/ws/cli` with the preview owner's own link,
 * so no program needs that person's credential.
 */
async function serveBridge(config: BridgeConfig): Promise<void> {
  const router = createTcpServer((client) => {
    const upstream = connect(config.controlSocket);
    client.pipe(upstream);
    upstream.pipe(client);
    client.on("error", () => upstream.destroy());
    upstream.on("error", () => client.destroy());
  });
  const links = new WebSocketServer({
    noServer: true,
    handleProtocols: (offered) => (offered.has("switchboard.v1") ? "switchboard.v1" : false),
  });
  links.on("connection", (client: WebSocket) => void joinPersonLink(client, config));
  const web = createHttpServer((_request, answer) => answer.writeHead(404).end());
  const path = new URL(personLinkUrl(config)).pathname;
  const expected = {
    daemon: readFileSync(config.bearerFiles.daemon, "utf8").trim(),
    gateway: readFileSync(config.bearerFiles.gateway, "utf8").trim(),
  };
  web.on("upgrade", (request, socket, head) => {
    const protocols = request.headers["sec-websocket-protocol"] ?? "";
    const matched = request.url === path ? matchBridgeBearer(protocols, expected) : undefined;
    if (!matched) {
      socket.end("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
      return;
    }
    expected[matched] = replenishBearer(config.bearerFiles[matched], matched);
    links.handleUpgrade(request, socket, head, (client) => links.emit("connection", client));
  });
  await Promise.all([
    new Promise<void>((ready) => router.listen(config.routerPort, "127.0.0.1", ready)),
    new Promise<void>((ready) => web.listen(config.personLinkPort, "127.0.0.1", ready)),
  ]);
  process.stdout.write("bridge-ready\n");
}

/** A WebSocket may close only with a code that an application may send. */
function closeCode(code: number): number {
  return code === 1000 || (code >= 3000 && code <= 4999) ? code : 1000;
}

async function joinPersonLink(client: WebSocket, config: BridgeConfig): Promise<void> {
  const waiting: { data: WebSocket.RawData; binary: boolean }[] = [];
  let upstream: WebSocket | undefined;
  client.on("message", (data, binary) => {
    if (upstream === undefined) waiting.push({ data, binary });
    else upstream.send(data, { binary });
  });
  client.on("error", () => client.terminate());
  client.on("close", (code) => upstream?.close(closeCode(code)));
  try {
    const owner = await PreviewOwner.signIn(config.stateDirectory, config.signInOrigin);
    const opened = await owner.openLink(config.organizationId);
    opened.on("message", (data, binary) => client.send(data, { binary }));
    opened.on("close", (code) => client.close(closeCode(code)));
    opened.on("error", () => client.terminate());
    if (client.readyState !== WebSocket.OPEN) return opened.close();
    for (const { data, binary } of waiting) opened.send(data, { binary });
    upstream = opened;
  } catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    client.close(1011);
  }
}

if (import.meta.main) {
  const file = process.argv[2];
  if (file === undefined) throw new Error("usage: preview-tui.ts BRIDGE.json");
  await serveBridge(readJson(resolve(file), bridgeConfigSchema));
}
