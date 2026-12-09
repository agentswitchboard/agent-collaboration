// Explicit negative controls own their witnesses and settle them before returning.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { runGatedBuild } from "./assert-tls-provider-graph.ts";

const root = resolve(import.meta.dirname, "../..");
const evidence = resolve(root, "tmp/2026-11-14-workerd-lifecycle/negative-controls");
mkdirSync(evidence, { recursive: true });
const base = [
  "nextest",
  "run",
  "--locked",
  "-p",
  "collaboration-central-cloudflare",
  "--features",
  "test-support",
  "--test",
  "integration",
  "--run-ignored",
  "only",
  "--config-file",
  "crates/collaboration-central-cloudflare/tests/support/lifecycle-nextest.toml",
  "--color",
  "never",
  "--success-output",
  "immediate",
];
for (const mode of ["timeout", "leak"]) {
  const selector =
    mode === "timeout" ? "lifecycle_child_owns_real_workerd" : "lifecycle_leak_negative_control";
  const env = { ...process.env, WORKERD_LIFECYCLE_CHILD: mode };
  let command: readonly string[] = [];
  // The nextest run compiles the Worker crate's native tests, so the gate approves it first.
  const result = runGatedBuild(
    {
      command: [
        "cargo",
        ...base,
        "-E",
        `test(=${`workspace_requests::workerd_host::lifecycle_tests::${selector}`})`,
      ],
      cwd: root,
      env,
    },
    "native-no-ring",
    (approved) => {
      command = approved.command;
      const [executable, ...arguments_] = approved.command;
      if (executable === undefined) throw new Error("the lifecycle control names no program");
      return spawnSync(executable, arguments_, { cwd: root, env, encoding: "utf8" });
    },
  );
  const output = result.stdout + result.stderr;
  let witnessPid: number | undefined;
  writeFileSync(resolve(evidence, `${mode}.log`), output);
  if (result.error !== undefined) throw result.error;
  if (mode === "timeout") {
    assert.equal(result.status, 100);
    assert.match(output, /1 timed out/);
    const match = output.match(/WORKERD_LIFECYCLE_READY (\d+) (\d+)/);
    assert.ok(match !== null, "zero-match or pre-readiness failure is not a timeout proof");
    // The bridge can remain an init-owned zombie on Linux after group death.
    // workerd is the resource the bridge must dispose/reap before it exits.
    assert.throws(() => process.kill(Number(match[2]), 0), { code: "ESRCH" });
  } else {
    const match = output.match(/WORKERD_LIFECYCLE_LEAK_PID (\d+)/);
    assert.ok(match !== null, "zero-match cannot establish a leak");
    const pid = Number(match[1]);
    witnessPid = pid;
    try {
      assert.equal(result.status, 0);
      assert.match(output, /^\s*LEAK\s/m);
      const gate = spawnSync("/bin/bash", [
        "-c",
        "if grep -Eq '^[[:space:]]*LEAK[[:space:]]' \"$1\"; then exit 1; fi",
        "gate",
        resolve(evidence, "leak.log"),
      ]);
      assert.equal(gate.status, 1, "genuine nextest LEAK must reject");
    } finally {
      // The deliberately leaked witness is a plain Node child, never a bridge.
      process.kill(pid, "SIGTERM");
    }
  }
  writeFileSync(
    resolve(evidence, `${mode}.json`),
    JSON.stringify(
      {
        command,
        exit: result.status,
        witnessPid,
      },
      null,
      2,
    ) + "\n",
  );
}
