import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { after, test } from "node:test";
import { WebSocket, WebSocketServer } from "ws";
import { once } from "node:events";
import { z } from "zod";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { CentralLink } from "./preview-central-signin.ts";
import { prepareMac } from "./preview-accounts.ts";
import {
  createStateDirectory,
  identifyProcess,
  loadState,
  saveState,
  takeDown,
} from "./preview-down.ts";
import {
  accountsSentinelName,
  type PreviewState,
  type ProductionSnapshot,
  type ProcessRecord,
} from "./preview-schemas.ts";
import { runWalkCommand } from "./preview-tui-command.ts";
import { walkSteps } from "./preview-report.ts";

const scratch = mkdtempSync(join(import.meta.dirname, "isolation-"));
after(() => rmSync(scratch, { recursive: true, force: true }));
function folder(name: string): string {
  return mkdtempSync(join(scratch, name));
}
function temporaryFolder(): string {
  const directory = mkdtempSync("/private/tmp/sbi-");
  afterTestFolders.push(directory);
  return directory;
}
const afterTestFolders: string[] = [];
after(() => {
  for (const directory of afterTestFolders) rmSync(directory, { recursive: true, force: true });
});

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

test("a state folder is made only in system temp and never over another", () => {
  assert.throws(() => createStateDirectory(join(import.meta.dirname, "state")), /system temp/u);
  const temp = temporaryFolder();
  const directory = createStateDirectory(join(temp, "fresh"));
  assert.ok(statSync(join(directory, ".preview-state")).isFile());
  assert.equal(statSync(directory).mode & 0o777, 0o700);
  assert.throws(() => createStateDirectory(directory), /not empty/u);
  assert.throws(
    () => createStateDirectory(join(temp, "a-name-that-leaves-no-room-for-any-socket")),
    /too long/u,
  );
});

test("a folder without the preview's own mark is never removed", async () => {
  const directory = temporaryFolder();
  writeFileSync(join(directory, "kept"), "somebody's work");
  await assert.rejects(
    takeDown(startingState(directory), { productionNow: () => quiet }),
    /not a folder that a preview made/u,
  );
  assert.ok(existsSync(join(directory, "kept")));
});

function lastingAccount() {
  const root = folder("lasting");
  const routerRoot = join(root, "router-root");
  mkdirSync(routerRoot, { mode: 0o700 });
  writeFileSync(join(root, accountsSentinelName), "");
  writeFileSync(join(routerRoot, "settings.jsonc"), "{}");
  return { root, routerRoot, home: join(root, "preview-home") };
}

for (const target of [
  "preview-home",
  ".claude/.claude.json",
  ".cursor/mcp.json",
  ".gemini/config/mcp_config.json",
  "settings.jsonc",
]) {
  test("refuse a linked " + target + " without changing the destination", () => {
    const { root, home, routerRoot } = lastingAccount();
    const destination = folder("external");
    const content = join(destination, "kept");
    writeFileSync(content, "{}", { mode: 0o640 });
    chmodSync(destination, 0o755);
    const outside = target === "preview-home" ? destination : content;
    const before = statSync(outside).mode;
    if (target === "preview-home") symlinkSync(destination, home);
    else {
      mkdirSync(home, { mode: 0o700 });
      if (target === "settings.jsonc") {
        rmSync(join(routerRoot, target));
        symlinkSync(content, join(routerRoot, target));
      } else {
        const path = join(home, target);
        mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
        symlinkSync(content, path);
      }
    }
    assert.throws(
      () =>
        prepareMac({
          name: "mac-a",
          stateDirectory: folder("run"),
          lastingRoot: root,
          proxyPort: 45001,
          mcpPort: 45002,
          codexRelease: "/fixture",
        }),
      /symbolic link/u,
    );
    assert.equal(statSync(outside).mode, before);
    assert.deepEqual(readdirSync(destination), ["kept"]);
    assert.equal(readFileSync(content, "utf8"), "{}");
  });
}

test("reject a non-temp path before creating parents", () => {
  const missing = join(scratch, "missing");
  assert.throws(() => createStateDirectory(join(missing, "state")), /system temp/u);
  assert.ok(!existsSync(missing));
});

test("a linked state directory cannot acquire a preview marker or a new mode", () => {
  const parent = temporaryFolder();
  const outside = join(parent, "outside");
  mkdirSync(outside);
  chmodSync(outside, 0o755);
  const link = join(parent, "link");
  symlinkSync(outside, link);
  for (const path of [link, join(link, "missing", "state")])
    assert.throws(() => createStateDirectory(path), /symbolic link/u);
  assert.equal(statSync(outside).mode & 0o777, 0o755);
  assert.deepEqual(readdirSync(outside), []);
});

test("unmarked state cannot signal a bystander or restore settings", async () => {
  const directory = temporaryFolder();
  const { root, routerRoot } = lastingAccount();
  const backup = join(routerRoot, "settings.before-preview");
  writeFileSync(backup, "original");
  writeFileSync(join(directory, "mac-a-settings-root"), root);
  const child = spawn(process.execPath, ["-e", "process.stdin.resume()"], {
    stdio: ["pipe", "ignore", "ignore"],
  });
  try {
    assert.ok(child.pid);
    saveState(startingState(directory, [identifyProcess("bystander", child.pid)]));
    await assert.rejects(
      takeDown(loadState(directory), { productionNow: () => quiet }),
      /not a folder that a preview made/u,
    );
    assert.equal(child.exitCode, null);
    assert.equal(child.signalCode, null);
    assert.equal(readFileSync(backup, "utf8"), "original");
    assert.equal(readFileSync(join(routerRoot, "settings.jsonc"), "utf8"), "{}");
  } finally {
    child.kill();
  }
});

test("both production snapshots exclude live processes from signals", async () => {
  const child = spawn(process.execPath, ["-e", "process.stdin.resume()"], {
    stdio: ["pipe", "ignore", "ignore"],
  });
  try {
    assert.ok(child.pid);
    const record = identifyProcess("bystander", child.pid);
    const serving = { ...quiet, routers: [record] };
    for (const first of [true, false]) {
      const directory = createStateDirectory(join(temporaryFolder(), "state"));
      const state = { ...startingState(directory, [record]), production: first ? serving : quiet };
      const result = await takeDown(state, { productionNow: () => (first ? quiet : serving) });
      assert.deepEqual(result.leftAlone, [record]);
      assert.equal(child.exitCode, null);
      assert.equal(child.signalCode, null);
    }
  } finally {
    child.kill();
  }
});

test("a Central call deadline terminates the socket and releases its timer and listeners", async (context) => {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  context.after(() => {
    server.close();
  });
  await once(server, "listening");
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const socket = new WebSocket(`ws://127.0.0.1:${address.port}`);
  context.after(() => socket.terminate());
  await once(socket, "open");
  const controller = new AbortController();
  let released = false;
  context.mock.method(runtimeClock, "deadline", (ms: number, reason: string) => {
    assert.equal(ms, 20000);
    assert.match(reason, /lookup: no answer/u);
    return {
      signal: controller.signal,
      release: () => {
        released = true;
      },
    };
  });
  const link = new CentralLink("org", socket);
  const closed = once(socket, "close");
  const reply = link.call("lookup", {}, z.string());
  controller.abort(new Error("deadline fired"));
  await assert.rejects(reply, /deadline fired/u);
  await closed;
  assert.ok(released);
  assert.equal(socket.listenerCount("message"), 0);
  assert.equal(socket.listenerCount("close"), 0);
});

const passing = JSON.stringify({
  startToChatListSeconds: 1,
  chatSwitchRoundtripSeconds: 1,
  rows: walkSteps.map((title, index) => ({
    step: index + 1,
    title,
    status: "passed",
    observed: "ok",
  })),
});
test("refuse a stale passing walk before running the command", () => {
  const directory = folder("walk");
  const output = join(directory, "app-walk.json");
  writeFileSync(output, passing);
  assert.throws(
    () => runWalkCommand('echo replaced > "$PREVIEW_WALK_OUTPUT"', directory, output),
    /stale/u,
  );
  assert.equal(readFileSync(output, "utf8"), passing);
});

test("a failed command cannot pass by writing a report", () => {
  const directory = folder("walk");
  const output = join(directory, "app-walk.json");
  writeFileSync(join(directory, "state.json"), passing);
  assert.throws(
    () =>
      runWalkCommand(
        'cat "$PREVIEW_STATE_FILE" > "$PREVIEW_WALK_OUTPUT"; exit 1',
        directory,
        output,
      ),
    /ended with 1/u,
  );
  assert.equal(readFileSync(output, "utf8"), passing);
});
