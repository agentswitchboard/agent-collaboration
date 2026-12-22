import assert from "node:assert/strict";
import { ChildProcess } from "node:child_process";
import { channel } from "node:diagnostics_channel";
import { mkdtempDisposable } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { z } from "zod";
import { fingerprint } from "../machines/owned-process.ts";
import { Receipt } from "../receipt.ts";
import { StagingDeploy } from "./staging-deploy.ts";

test("incomplete inventory stops StagingDeploy before the deploy process starts", async (): Promise<void> => {
  await using directory = await mkdtempDisposable(join(tmpdir(), "deploy-inventory-"));
  const inventory = {
    complete: false,
    productPin: "fixture-pin",
    pinnedVersionHealthy: true,
    versions: [],
    activeWeights: [],
    rawNamespaces: [],
  };
  const executable = { path: process.execPath, sha256: await fingerprint(process.execPath) };
  const inventoryArguments = ["--eval", "console.log(process.argv[1])", JSON.stringify(inventory)];
  const deployScript = "process.exit(0)";
  const deploy = new StagingDeploy(
    {
      executable,
      inventoryArguments,
      arguments: ["--eval", deployScript],
      cwd: directory.path,
      timeoutSeconds: 10,
      cfBundle: executable,
      undiciFactoryExport: "unused",
    },
    new Receipt(directory.path),
    inventory.productPin,
  );

  // Observe spawn itself, even if the deploy preload would fail before running its script.
  const children: ChildProcess[] = [];
  const processes = channel("child_process");
  function recordChild(message: unknown): void {
    if (
      typeof message === "object" &&
      message !== null &&
      "process" in message &&
      message.process instanceof ChildProcess
    )
      children.push(message.process);
  }
  processes.subscribe(recordChild);
  try {
    await assert.rejects(deploy.run(), (error: unknown): boolean => {
      assert.ok(error instanceof z.ZodError);
      assert.deepEqual(
        error.issues.map((issue): PropertyKey[] => issue.path),
        [["complete"]],
      );
      return true;
    });
  } finally {
    processes.unsubscribe(recordChild);
  }

  const invocations = children.map((child): string[] => child.spawnargs);
  const deployInvocations = invocations.filter((args): boolean => args.includes(deployScript));
  assert.equal(deployInvocations.length, 0);
  assert.deepEqual(invocations, [[process.execPath, ...inventoryArguments]]);
});
