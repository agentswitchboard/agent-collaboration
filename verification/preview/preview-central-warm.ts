import { mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { requestIdentity } from "../clients/request-identity.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { macEnvironment } from "./preview-accounts.ts";
import { publishCentralRoot } from "./preview-central-root.ts";
import {
  createOwnerWorkspace,
  millisecondsUntilTickets,
  ownerEmail,
  readSigningKeys,
  startServers,
} from "./preview-central-signin.ts";
import { reservePorts, stopRecorded } from "./preview-down.ts";
import type { ProcessRecord } from "./preview-schemas.ts";

export async function initializeCentral(
  root: string,
  codexRouter: string,
  signInHost: string,
  wait: boolean,
  signal: AbortSignal,
): Promise<string> {
  const stateDirectory = join(root, "init-tmp");
  mkdirSync(stateDirectory, { mode: 0o700 });
  const processes: ProcessRecord[] = [];
  const stage = async () => {
    const [centralPort, signInPort] = await reservePorts(2);
    if (!centralPort || !signInPort) throw new Error("missing preview ports");
    const serviceId = requestIdentity();
    const origins = await startServers(
      {
        stateDirectory,
        storage: root,
        centralPort,
        signInPort,
        serviceId,
        codexRouter,
        signInHost,
        environment: macEnvironment({ home: stateDirectory, codexHome: stateDirectory }),
      },
      (record) => processes.push(record),
    );
    signal.throwIfAborted();
    const { link } = await createOwnerWorkspace(root, origins);
    try {
      const keys = await readSigningKeys(link);
      const earliestActivateAtMs = keys.nowMs + millisecondsUntilTickets(keys);
      if (wait) {
        let remaining = millisecondsUntilTickets(keys);
        while (remaining > 0) {
          signal.throwIfAborted();
          await runtimeClock.delay(Math.min(remaining, 1000));
          remaining = millisecondsUntilTickets(await readSigningKeys(link));
        }
      }
      return {
        schemaVersion: 1 as const,
        organizationId: link.organizationId,
        signInPort,
        serviceId,
        ownerEmail,
        stagedAtMs: earliestActivateAtMs - 600_000,
        earliestActivateAtMs,
      };
    } finally {
      link.close();
    }
  };
  const metadata = await stage().finally(async () => {
    const outcomes = [];
    for (const record of processes.reverse()) outcomes.push(await stopRecorded(record));
    if (outcomes.includes("running")) throw new Error("Central initialization still running");
    rmSync(stateDirectory, { recursive: true });
  });
  signal.throwIfAborted();
  publishCentralRoot(root, metadata);
  const activation = new Date(metadata.earliestActivateAtMs);
  return `Earliest ticket activation ${activation.toISOString()} (${activation.toString()})\n`;
}
