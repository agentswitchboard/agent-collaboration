import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { parse } from "smol-toml";
import { targetSchema } from "../observations/features/target.ts";
import { requestIdentity } from "../clients/request-identity.ts";
import {
  featureTarget,
  initializeRoot,
  macEnvironment,
  openLastingRoot,
  prepareMac,
  requireNoProductionPorts,
  requireSeparatePlace,
  type MacPlan,
} from "./preview-accounts.ts";
import {
  connectionsTo,
  createStateDirectory,
  descendantsOf,
  identifyProcess,
  launchProcess,
  livingRecords,
  loadState,
  parseProcesses,
  productionChanges,
  reservePorts,
  saveState,
  takeDown,
  teardownSucceeded,
} from "./preview-down.ts";
import {
  buildReport,
  renderPreviewReport,
  reportSucceeded,
  walkNotRun,
  walkSteps,
} from "./preview-report.ts";
import {
  accountsSentinelName,
  protectedPorts,
  walkRowSchema,
  type Addresses,
  type PreviewState,
  type ProcessRecord,
  type ProductionSnapshot,
  type ReadyState,
} from "./preview-schemas.ts";
import { requiredChecksForCheckouts, missingRequiredChecks } from "./preview-required.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { automaticWalk, withInterruptSignal } from "./preview-tui-command.ts";
import { launcherEvents, PreviewRun } from "./preview-stack.ts";

const scratch = mkdtempSync("/private/tmp/sbp-test-");
after(() => rmSync(scratch, { recursive: true, force: true }));
let folders = 0;
function folder(name = "case"): string {
  const path = join(scratch, `${name}${(folders += 1)}`);
  mkdirSync(path, { mode: 0o700 });
  return path;
}

const commit = "0123456789abcdef0123456789abcdef01234567";
const digest = "a".repeat(128);
const quiet: ProductionSnapshot = { routers: [], listeners: [], launchAgents: [] };

function startingState(directory: string, processes: ProcessRecord[] = []): PreviewState {
  const checkout = { directory: "/checkout", commit, dirty: false };
  const binary = { path: "/checkout/program", sha512: digest };
  return {
    schemaVersion: 1,
    phase: "starting",
    stateDirectory: directory,
    startedAt: "2026-12-28T12:00:00.000Z",
    production: quiet,
    processes,
    ports: [],
    checkouts: { router: checkout, website: { ...checkout, dirty: true } },
    binaries: { codexRouter: binary, agentCollaboration: binary, previewRouterHost: binary },
  };
}

function addresses(): Addresses {
  const mac = (name: "mac-a" | "mac-b"): Addresses["macs"][number] => ({
    name,
    label: name,
    accounts: { kind: "none" },
    machineId: requestIdentity(),
    serviceId: requestIdentity(),
    proxyPort: 45001,
    mcpPort: 45002,
    routerRoot: `/p/${name}-root`,
    home: `/p/${name}-home`,
    codexHome: `/p/${name}-codex`,
    serviceDirectory: `/p/${name}-root/agent-communication`,
    folder: `/p/${name}-work`,
  });
  return {
    centralOrigin: "http://127.0.0.1:45003",
    centralLinkOrigin: "ws://127.0.0.1:45003",
    signInOrigin: "http://127.0.0.1:45004",
    organizationId: requestIdentity(),
    ownerPersonId: requestIdentity(),
    workspaceId: requestIdentity(),
    areaId: requestIdentity(),
    callerSessionId: requestIdentity(),
    macs: [mac("mac-a"), mac("mac-b")],
  };
}

function readyState(): ReadyState {
  return {
    ...startingState("/private/tmp/sb-preview-x"),
    phase: "ready",
    readyAt: "2026-12-28T12:01:00.000Z",
    addresses: addresses(),
    isolation: {
      scannedConfigurations: ["/p/settings.jsonc"],
      inspectedProcesses: [4242],
      connectionsToProduction: [],
    },
  };
}

/** An installed Codex release stands here only as a folder: nothing of it is started. */
function preparedMac(lastingRoot?: string): MacPlan {
  const codexRelease = folder("codex");
  return prepareMac({
    name: "mac-a",
    stateDirectory: folder("state"),
    lastingRoot,
    proxyPort: 45001,
    mcpPort: 45002,
    codexRelease,
  });
}

/** The real `ps`, `lsof` and signals, on a process that this test owns. */
async function ownProcess(directory: string, script: string): Promise<ProcessRecord> {
  return launchProcess({
    role: "test process",
    command: [process.execPath, "-e", script],
    environment: { PATH: process.env["PATH"] },
    directory,
    log: join(directory, `process-${(folders += 1)}.log`),
  });
}

test("a fresh Mac names only its own ports and starts no program", () => {
  const plan = preparedMac();
  const settings = readFileSync(join(plan.routerRoot, "settings.jsonc"), "utf8");
  assert.equal(settings.match(/"enabled": false/gu)?.length, 6, "three programs, three keep-warms");
  assert.equal(plan.configurations.length, 7);
  for (const file of plan.configurations) assert.equal(statSync(file).mode & 0o777, 0o600, file);
  for (const file of plan.configurations.slice(1, 5))
    assert.match(readFileSync(file, "utf8"), /127\.0\.0\.1:45002\/mcp\/coordination/u, file);
  const profile = JSON.stringify(
    parse(readFileSync(join(plan.codexHome, "codex-router-debug.config.toml"), "utf8")),
  );
  assert.match(profile, /127\.0\.0\.1:45001\/v1/u);
  const config = parse(readFileSync(join(plan.codexHome, "config.toml"), "utf8"));
  assert.deepEqual(structuredClone(config["mcp_servers"]), {
    "agent-router-session": { url: "http://127.0.0.1:45002/mcp/session" },
    "agent-router-coordination": { url: "http://127.0.0.1:45002/mcp/coordination" },
    "agent-router-workspace": { url: "http://127.0.0.1:45002/mcp/workspace" },
    "preview-person-question": {
      command: process.execPath,
      args: [fileURLToPath(new URL("../fixtures/person-question-mcp.ts", import.meta.url))],
    },
  });
  assert.ok(!existsSync(join(plan.codexHome, "auth.json")), "no login is copied");
});

test("a preview process inherits an isolated home and none of the caller's names", () => {
  process.env["SWITCHBOARD_SESSION_ID"] = "the caller";
  process.env["CLAUDE_CODE_SESSION_ID"] = "the caller";
  try {
    const environment = macEnvironment({ home: "/p/home", codexHome: "/p/codex" });
    assert.equal(environment["HOME"], "/p/home");
    assert.equal(environment["CLAUDE_CONFIG_DIR"], "/p/home/.claude");
    assert.equal(environment["CODEX_HOME"], "/p/codex");
    assert.equal(environment["AGY_CLI_FORCE_FILE_TOKEN_STORAGE"], "1");
    assert.ok(!Object.values(environment).includes("the caller"));
  } finally {
    delete process.env["SWITCHBOARD_SESSION_ID"];
    delete process.env["CLAUDE_CODE_SESSION_ID"];
  }
});

test("a configuration with a production port stops the run", () => {
  const directory = folder();
  const write = (name: string, body: string): string => {
    const file = join(directory, name);
    writeFileSync(file, body);
    return file;
  };
  for (const port of [19741, 19742, 19743])
    assert.throws(
      () => requireNoProductionPorts([write(`${port}`, `http://127.0.0.1:${port}/mcp`)]),
      new RegExp(`production port ${port}`, "u"),
    );
  requireNoProductionPorts([write("free", "http://127.0.0.1:51974/mcp and 197421")]);
});

test("init-root makes a private root once and copies nothing", () => {
  const owner = folder("owner");
  mkdirSync(join(owner, ".codex-router"));
  writeFileSync(join(owner, ".codex-router", "secret"), "the owner's");
  const requested = join(folder("roots"), "mac-a");
  const { root, routerRoot, home } = initializeRoot(requested, owner);
  for (const made of [root, routerRoot, home]) assert.equal(statSync(made).mode & 0o777, 0o700);
  for (const marked of [root, routerRoot])
    assert.ok(existsSync(join(marked, accountsSentinelName)), marked);
  assert.ok(!home.startsWith(routerRoot), "agents work beside the Router's root");
  assert.ok(!existsSync(join(routerRoot, "secrets")), "only a sign-in creates it");
  assert.throws(() => initializeRoot(requested, owner), /already exists/u);
  assert.equal(openLastingRoot(root).home, home);
  assert.throws(() => openLastingRoot(folder("plain")), /was not made by/u);
});

test("init-root refuses the owner's Routers, a link to one, and a Git checkout", () => {
  const owner = folder("owner");
  for (const name of [".codex-router", ".codex-router-debug", ".codex"]) {
    const owned = join(owner, name);
    mkdirSync(owned);
    const link = join(owner, `link-to${name}`);
    symlinkSync(owned, link);
    for (const place of [owned, join(owned, "inside"), join(link, "inside"), owner])
      assert.throws(() => requireSeparatePlace(place, owner), /is, contains or lies in/u, place);
  }
  const repository = folder("repository");
  mkdirSync(join(repository, ".git"));
  assert.throws(() => initializeRoot(join(repository, "deep", "root"), owner), /Git checkout/u);
});

test("a lasting home keeps what a sign-in wrote and gets this run's ports", () => {
  const { root, routerRoot, home } = initializeRoot(join(folder("roots"), "a"), folder("owner"));
  writeFileSync(
    join(home, ".claude.json"),
    JSON.stringify({
      account: "signed in",
      mcpServers: { own: { url: "http://127.0.0.1:9/x" }, "agent-router-session": { url: "old" } },
    }),
  );
  const plan = preparedMac(root);
  assert.equal(plan.routerRoot, routerRoot);
  const kept = JSON.parse(readFileSync(join(home, ".claude.json"), "utf8"));
  assert.equal(kept.account, "signed in");
  assert.deepEqual(kept.mcpServers.own, { url: "http://127.0.0.1:9/x" });
  assert.equal(kept.mcpServers["agent-router-session"].url, "http://127.0.0.1:45002/mcp/session");
});

test("the target is one that the feature checks accept, with each program's own start", () => {
  const target = targetSchema.parse(featureTarget(addresses(), "/checkout/agent-collaboration"));
  assert.equal(target.callerEndpointId, "claude-local");
  const starts = Object.fromEntries(target.programs.map((one) => [one.name, one]));
  assert.equal(starts["Codex"]?.asking, undefined);
  assert.deepEqual(starts["Codex"]?.auto, { mode: "auto", model: "gpt-6-luna", effort: "low" });
  assert.deepEqual(starts["Codex"]?.questionTool, {
    server: "preview-person-question",
    tool: "ask_person_choice",
    choice: "cobalt",
  });
  assert.deepEqual(starts["Cursor"]?.auto, { mode: "auto" });
  assert.deepEqual(starts["Cursor"]?.asking, { mode: "agent" });
  assert.equal(starts["Antigravity"]?.auto.effort, undefined);
  assert.equal(target.otherMac?.folder, "/p/mac-b-work");
});

test("a half-written event line waits for its end", () => {
  const line = JSON.stringify({
    event: "deviceCode",
    userCode: "SHOP-LION",
    verificationLink: "http://127.0.0.1:45004/device",
    machineId: requestIdentity(),
  });
  assert.equal(launcherEvents(line.slice(0, 40)).length, 0);
  assert.equal(launcherEvents(`${line}\n${line.slice(0, 40)}`).length, 1);
});

test("reserved ports are different, free and never the owner's", async () => {
  const ports = await reservePorts(8);
  assert.equal(new Set(ports).size, 8);
  assert.ok(ports.every((port) => !protectedPorts.includes(port)));
});

test("ps lines keep a start time and a program with spaces apart", () => {
  const [listed] = parseProcesses("  71    70 Mon Dec 28 12:01:09 2026     /x/Some App/codex  \n");
  assert.deepEqual(listed, {
    pid: 71,
    parent: 70,
    startedAt: "Mon Dec 28 12:01:09 2026",
    command: "/x/Some App/codex",
  });
});

test("down stops the recorded process, its children and nothing with a changed identity", async () => {
  const directory = createStateDirectory(join(scratch, "down"));
  const childScript = "setInterval(()=>{},1000)";
  const parent = await ownProcess(
    directory,
    `require("node:child_process").spawn(process.execPath,["-e",${JSON.stringify(childScript)}],{detached:true,stdio:"ignore"});${childScript}`,
  );
  const deadline = runtimeClock.monotonicNow() + 5_000;
  while (descendantsOf([parent]).length === 0 && runtimeClock.monotonicNow() < deadline)
    await immediate();
  const [child] = descendantsOf([parent]);
  assert.ok(child, "the child was never seen");
  const bystander = spawn(process.execPath, ["-e", childScript], { stdio: "ignore" });
  try {
    assert.ok(bystander.pid);
    const real = identifyProcess("bystander", bystander.pid);
    // The number was recorded, but for a process that ended before this one began.
    const reused = { ...real, startedAt: "Mon Jan  1 00:00:00 2024" };
    const renamed = { ...real, command: "/x/codex-router" };
    const state = startingState(directory, [reused, renamed, parent]);
    saveState(state);
    const receipt = await takeDown(loadState(directory), { productionNow: () => quiet });
    assert.deepEqual(
      receipt.stopped.map((one) => one.pid),
      [parent.pid, child.pid],
    );
    assert.equal(receipt.leftAlone.length, 2);
    assert.equal(bystander.exitCode, null);
    assert.equal(bystander.signalCode, null);
    assert.ok(teardownSucceeded(receipt));
    assert.ok(!existsSync(directory));
  } finally {
    bystander.kill();
  }
});

test("a process that starts while the run is being taken down does not stay", async () => {
  const directory = createStateDirectory(join(scratch, "late"));
  const run = new PreviewRun(startingState(directory));
  assert.deepEqual(run.stop().processes, []);
  const late = await ownProcess(directory, "setInterval(()=>{},1000)");
  assert.throws(() => run.record(late), /started too late/u);
  const deadline = runtimeClock.monotonicNow() + 5_000;
  while (livingRecords([late]).length > 0 && runtimeClock.monotonicNow() < deadline)
    await immediate();
  assert.equal(livingRecords([late]).length, 0);
});

test("a port that is still open keeps the state for another try", async () => {
  const directory = createStateDirectory(join(scratch, "open"));
  const server = createServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const address = server.address();
    assert.ok(address !== null && typeof address === "object");
    const state = { ...startingState(directory), ports: [address.port] };
    const receipt = await takeDown(state, { productionNow: () => quiet });
    assert.deepEqual(receipt.openPorts, [address.port]);
    assert.equal(receipt.stateRemoved, false);
    assert.ok(existsSync(directory));
    assert.equal(connectionsTo(address.port, [process.pid]).length, 1, "lsof sees this process");
    assert.equal(connectionsTo(19742, [process.pid]).length, 0);
  } finally {
    server.close();
  }
});

test("a production Router that ended or a changed LaunchAgent is reported", () => {
  const router = { role: "production Router", pid: 7, startedAt: "then", command: "/r" };
  const before: ProductionSnapshot = {
    routers: [router],
    listeners: [{ port: 19742, pid: 7 }],
    launchAgents: [{ name: "a.plist", sha512: digest }],
  };
  assert.deepEqual(productionChanges(before, structuredClone(before)), []);
  assert.equal(productionChanges(before, { ...before, routers: [] }).length, 1);
  assert.equal(
    productionChanges(before, { ...before, routers: [{ ...router, startedAt: "now" }] }).length,
    1,
  );
  assert.equal(
    productionChanges(before, {
      ...before,
      launchAgents: [...before.launchAgents, { name: "b.plist", sha512: digest }],
    }).length,
    1,
  );
});

test("a skipped requirement turns an otherwise passing report red", () => {
  const report = buildReport({
    state: readyState(),
    rows: [
      {
        feature: "live",
        subject: "link",
        check: "two-mac-linked",
        status: "passed",
        observed: "linked",
      },
      {
        feature: "live",
        subject: "Codex",
        check: "codex-live-prompt",
        status: "notRun",
        observed: "no sign-in",
      },
    ],
    requiredChecks: ["codex-live-prompt", "app 4", "board-post-without-join"],
    walk: walkNotRun("no app"),
    createdAt: "2026-12-28T12:10:00.000Z",
  });
  assert.equal(reportSucceeded({ ...report, missingRequired: [] }), true);
  assert.equal(reportSucceeded(report), false);
  assert.deepEqual(report.missingRequired, [
    "codex-live-prompt",
    "app 4: a new chat with Codex",
    "board-post-without-join",
  ]);
  const tui = { ...report.commits.router, note: "prebuilt signed binaries from manifest" };
  const emptyDiff = () => ({ status: 0, stdout: "", stderr: "" });
  const ids = requiredChecksForCheckouts({ ...report.commits, tui }, emptyDiff);
  const appIds = ids.filter((id) => id.startsWith("app "));
  const missingRequired = missingRequiredChecks(report, appIds);
  assert.equal(missingRequired.length, 8);
  assert.equal(reportSucceeded({ ...report, missingRequired }), false);
  const text = renderPreviewReport(report);
  const first = text.split("\n")[1] ?? "";
  assert.match(first, /^Not tested \(11\): codex-live-prompt, app 1/u);
  assert.ok(first.includes("app 4 (a new chat with Codex)"));
  assert.ok(first.endsWith("board-post-without-join."));
  assert.ok(
    text.includes(
      "## Failed\n\nNone.\n\n## Missing required checks (run ended red)\n\n- codex-live-prompt",
    ),
  );
});

test("the report lists the commits, counts, failures and times in order", () => {
  const report = buildReport({
    state: readyState(),
    rows: [
      { feature: "board", subject: "this chat", check: "posts", status: "passed", observed: "x" },
      {
        feature: "tools",
        subject: "Codex",
        check: "sees tools",
        status: "notRun",
        observed: "not signed in",
      },
      {
        feature: "person",
        subject: "switchboard",
        check: "sign-in",
        status: "failed",
        observed: "exit 1",
      },
    ],
    walk: {
      startToChatListSeconds: 7.7,
      chatSwitchRoundtripSeconds: null,
      rows: [
        {
          step: 6,
          title: "a picture",
          status: "failed",
          observed: "nothing drawn",
          picture: "blank",
        },
      ],
    },
    createdAt: "2026-12-28T12:10:00.000Z",
  });
  assert.deepEqual(report.counts, { passed: 1, failed: 2, notRun: walkSteps.length });
  assert.equal(report.walk.length, walkSteps.length, "a walk cannot leave a step out");
  assert.equal(reportSucceeded(report), false);
  const text = renderPreviewReport(report);
  const places = [
    `Router: \`${commit}\``,
    `Website: \`${commit}\` (**uncommitted changes**)`,
    "App: not part of this run",
    "passed 1, failed 2, notRun 9",
    "person / switchboard: sign-in: exit 1",
    "app 6: a picture: nothing drawn",
    "listed: 7.7 s",
    "back: not measured",
    "## Isolation",
  ].map((words) => text.indexOf(words));
  assert.ok(
    places.every((place) => place >= 0),
    JSON.stringify(places),
  );
  assert.deepEqual(
    places,
    places.toSorted((one, other) => one - other),
  );
});

test("each failed step shows its last screen directly below its failure", () => {
  const walk = walkNotRun("skipped");
  walk.rows = ["  > First  \n", "output\n```", ""].map((lastScreen, index) => ({
    step: index + 1,
    title: "chat",
    status: "failed",
    observed: "timeout",
    lastScreen,
  }));
  const report = buildReport({
    state: readyState(),
    rows: [],
    walk,
    createdAt: "2026-12-28T12:10:00.000Z",
  });
  assert.ok(
    renderPreviewReport(report).includes(
      [
        "## Failed",
        "",
        "- app 1: chat: timeout",
        "```text",
        "  > First",
        "```",
        "- app 2: chat: timeout",
        "````text",
        "output",
        "```",
        "````",
        "- app 3: chat: timeout",
        "```text",
        "(blank screen)",
        "```",
      ].join("\n"),
    ),
  );
});

test("what did not run is never a pass, and a blank picture always fails", () => {
  const report = buildReport({
    state: readyState(),
    rows: [],
    walk: walkNotRun("no app"),
    createdAt: "2026-12-28T12:10:00.000Z",
  });
  assert.deepEqual(report.counts, { passed: 0, failed: 0, notRun: walkSteps.length });
  assert.equal(reportSucceeded(report), false);
  const blank = { step: 6, title: "a picture", observed: "drawn", picture: "blank" };
  assert.equal(walkRowSchema.safeParse({ ...blank, status: "passed" }).success, false);
  assert.equal(walkRowSchema.safeParse({ ...blank, status: "failed" }).success, true);
});

test("the command refuses an unknown word and a state that is not there", () => {
  const missingDir = join(scratch, "missing-settings");
  const ask = (...args: string[]): { status: number | null; stderr: string } =>
    spawnSync(process.execPath, [join(import.meta.dirname, "preview.ts"), ...args], {
      encoding: "utf8",
      env: { ...process.env, SWITCHBOARD_PREVIEW_CONFIG: join(missingDir, "config.json") },
    });
  assert.equal(ask("--help").status, 0);
  assert.equal(ask("dance").status, 1);
  assert.match(ask("up", "--state-dir", join(scratch, "x")).stderr, /switchboard-dir/u);
  assert.ok(!existsSync(join(scratch, "x")), "a refused start leaves nothing behind");
  assert.equal(ask("down", "--state-dir", realpathSync(scratch)).status, 1);
});

function immediate(): Promise<void> {
  return new Promise((resolve) => setImmediate(resolve));
}

test("an aborted app walk stops before looking for scripts", async () => {
  const walk = automaticWalk(readyState(), "unused", undefined, undefined, AbortSignal.abort());
  await assert.rejects(walk, /stopped by signal/u);
});

test("interrupts abort work and remove both listeners", async () => {
  const names = ["SIGTERM", "SIGINT"] as const;
  const listeners = () => names.map((key) => process.listeners(key));
  for (const name of names) {
    const before = listeners();
    let aborted = false;
    const work = withInterruptSignal(async (signal) => {
      process.emit(name, name);
      aborted = signal.aborted;
    });
    await assert.rejects(work, new RegExp("stopped by " + name, "u"));
    assert.ok(aborted);
    assert.deepEqual(listeners(), before);
  }
});
