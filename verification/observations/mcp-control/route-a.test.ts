import assert from "node:assert/strict";
import { ChildProcess } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { createFileFixtureDirectory } from "../../test-support/fixture-directory.ts";
import { HealthUnavailable } from "../runtime/runtime-configuration.ts";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import { processOperations } from "../runtime/runtime-processes.ts";
import { ready } from "./route-a.ts";

test("Route A waits for a late Claude proxy but rejects a wrong version or malformed reply", async (t) => {
  const runDirectory = createFileFixtureDirectory("route-a");
  t.after(() => rmSync(runDirectory, { recursive: true, force: true }));
  const serviceDirectory = join(runDirectory, "agent-communication");
  const routerRoot = join(runDirectory, "router-root");
  const child = Object.assign(new ChildProcess(), { pid: process.pid });
  mkdirSync(serviceDirectory);
  writeFileSync(
    join(runDirectory, "debug-host-context.json"),
    JSON.stringify({
      kind: "debugHostPrepared",
      hostPid: child.pid,
      runDirectory,
      serviceDirectory,
      workspace: join(runDirectory, "agent-workspace"),
      routerRoot,
      parentSessionId: "route-a-parent",
      parentEndpointId: "claude-local",
      sessionBearerTokenPath: join(routerRoot, "mcp-tokens", "parent"),
    }),
  );
  const selector = (name: string) => ({
    transport: "streamableHttp",
    url: `http://127.0.0.1:51234/mcp/${name}`,
  });
  const serviceId = "019f0000-0000-7000-8000-000000000101";
  writeFileSync(
    join(serviceDirectory, "service.json"),
    JSON.stringify({
      version: 4,
      serviceId,
      serviceEpoch: "019f0000-0000-7000-8000-000000000102",
      mcp: {
        session: selector("session"),
        coordination: selector("coordination"),
        workspace: selector("workspace"),
      },
    }),
  );
  t.mock.method(processOperations, "table", () => new Map());
  const delays: number[] = [];
  t.mock.method(runtimeClock, "delay", async (ms: number) => {
    delays.push(ms);
    assert.equal(delays.length, 1, "permanent failures must not retry");
  });
  const plan = { runDirectory, deadline: "2099-01-01T00:00:00Z", port: 18791, version: "fixture" };
  const probe = () => ready(plan, child, new Map(), new AbortController().signal);
  const replies = [
    Response.json({ binary_version: plan.version }),
    Response.json({ binary_version: "wrong" }),
    new Response("malformed"),
  ];
  let attempts = 0;
  t.mock.method(globalThis, "fetch", async () => {
    if (++attempts === 1) throw new TypeError("fetch failed");
    return replies.shift();
  });

  assert.equal((await probe()).serviceId, serviceId);
  assert.deepEqual(delays, [150]);
  await assert.rejects(probe(), /Router version mismatch/);
  await assert.rejects(probe(), HealthUnavailable);
  assert.equal(attempts, 4);
});
