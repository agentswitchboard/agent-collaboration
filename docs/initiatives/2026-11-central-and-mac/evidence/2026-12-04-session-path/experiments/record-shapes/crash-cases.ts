import assert from "node:assert/strict";
import { fork } from "node:child_process";
import { once } from "node:events";
import { join } from "node:path";
import { appendFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { ActionReceipts, checkOutcomes } from "./action-receipts.ts";
import { stages } from "./crash-worker.ts";
import type { CrashInput, LiveFrame, Stage } from "./crash-worker.ts";
import { createJourney, fixtureId, liveMessage, liveOnlySuffix, recordId, replacementRecordId, viewHash } from "./journey-data.ts";
import type { Fact, Shape } from "./journey-data.ts";
import { DeviceCopy, inspectResponse, SqliteRecord } from "./sqlite-record.ts";
import type { EncodedResponse } from "./sqlite-record.ts";

interface WorkerBoundary {
  readonly stage: Stage;
  readonly response?: EncodedResponse;
  readonly live: LiveFrame;
}

interface CrashResult {
  readonly shape: Shape;
  readonly stage: Stage;
  readonly signal: NodeJS.Signals;
  readonly previousPosition: number;
  readonly reopenedPosition: number;
  readonly appliedPositionAfterRecovery: number;
  readonly survivingBody: string;
  readonly recoveredOpenItem: "interrupted" | "finished" | "provider-unknown";
  readonly phoneAppliedBeforeKill: boolean;
  readonly priorRecord: string;
  readonly currentRecord: string;
  readonly phoneRecoveryReply: string;
  readonly laptopRecoveryReply: string;
  readonly laptopRecoveryBytes: number;
  readonly foldedTailRecoveryBytes: number | null;
  readonly agrees: boolean;
  readonly savedOutcomeAfterCrash: string;
  readonly providerContinuedAfterRouterKill: boolean;
  readonly interruptedItems: number;
  readonly volatilePhonePreviewAndLateLaptopRefusal: boolean;
}

function liveOverlay(device: DeviceCopy, attachment: string, frame: LiveFrame): string | null {
  if (frame.attachment !== attachment || frame.record !== device.position?.record ||
      frame.base !== device.position.through) return null;
  const item = device.items.get(frame.itemId);
  if (item?.state !== "open") return null;
  return item.body + frame.addition;
}

function boundedBoundary(worker: ReturnType<typeof fork>): Promise<WorkerBoundary> {
  return new Promise((resolve, reject) => {
    // Only the receipt bounds the interleaving. This watchdog catches a broken harness.
    const watchdog = setTimeout(() => {
      worker.kill("SIGKILL");
      reject(new Error("Worker did not reach the declared cut"));
    }, 10_000);
    worker.once("message", (boundary: WorkerBoundary) => {
      clearTimeout(watchdog);
      resolve(boundary);
    });
    worker.once("exit", (code, signal) => {
      clearTimeout(watchdog);
      reject(new Error(`Worker exited before cut: ${code} ${signal}`));
    });
    worker.once("error", reject);
  });
}

function commitSeed(path: string, shape: Shape, seed: readonly Fact[]): void {
  const store = new SqliteRecord(path, shape);
  for (let index = 0; index < seed.length; index += 40) store.save(seed.slice(index, index + 40));
  store.checkpoint();
  store.close();
}

async function runCase(caseDirectory: string, shape: Shape, stage: Stage,
  providerContinues = false): Promise<CrashResult> {
  mkdirSync(caseDirectory);
  const path = join(caseDirectory, shape === "provider" ? "provider-transcript.sqlite" : "router-transcript.sqlite");
  const operationPath = join(caseDirectory, "operations.sqlite");
  // The provider arm leaves transcript writes in the harness which stands in for an external provider.
  const seed = createJourney()[0]?.facts;
  assert(seed !== undefined);
  commitSeed(path, shape, seed);
  const provider = shape === "provider" ? new SqliteRecord(path, "provider") : null;
  const spectator = new SqliteRecord(path, shape, { readOnly: true });
  const phone = new DeviceCopy();
  const laptop = new DeviceCopy();
  phone.install(spectator.read(null));
  laptop.install(spectator.read(null));
  const baseline = phone.position;
  assert(baseline !== null);
  const savedBody = phone.items.get(fixtureId(liveMessage))?.body;
  assert(savedBody === "Saved assistant prefix.");
  const finish: Fact = { version: baseline.through + 1, itemId: fixtureId(liveMessage), place: liveMessage,
    kind: "message", operation: "finish", state: "finished", body: savedBody + " Committed finish.", partCount: 1 };
  const operations = new ActionReceipts(operationPath);
  operations.recordFixtureOutcomes();
  operations.close();
  if (provider !== null && stage === "before-commit") {
    provider.beginWrite();
    provider.writeInside([finish]);
  } else if (provider !== null && stage !== "before-write") provider.save([finish]);

  const worker = fork(fileURLToPath(new URL("./crash-worker.ts", import.meta.url)), [shape, stage], {
    stdio: ["ignore", "ignore", "inherit", "ipc"],
  });
  const boundaryPromise = boundedBoundary(worker);
  const exited = once(worker, "exit");
  const oldAttachment = fixtureId(100_005);
  const live: LiveFrame = { attachment: oldAttachment, record: baseline.record,
    base: baseline.through, itemId: fixtureId(liveMessage), addition: liveOnlySuffix };
  const input: CrashInput = { path, fact: finish, position: baseline, live };
  worker.send(input);
  let appliedBeforeKill = false;
  let workerSignal: unknown;
  let delayedLive: LiveFrame | undefined;
  try {
    const boundary = await boundaryPromise;
    assert.equal(boundary.stage, stage);
    assert.equal(liveOverlay(phone, oldAttachment, boundary.live), savedBody + liveOnlySuffix);
    assert.equal(phone.position?.through, baseline.through);
    assert.equal(phone.items.get(fixtureId(liveMessage))?.body, savedBody);
    delayedLive = boundary.live;
    const commitExists = stage !== "before-write" && stage !== "before-commit";
    assert.equal(spectator.cut().through, baseline.through + (commitExists ? 1 : 0));
    const staged = new DeviceCopy();
    staged.install(spectator.read(null));
    assert.equal(staged.items.get(fixtureId(liveMessage))?.state, commitExists ? "finished" : "open");
    if (stage === "one-device-applied") {
      assert(boundary.response !== undefined);
      phone.install(boundary.response);
      assert.equal(phone.items.get(fixtureId(liveMessage))?.body, finish.body);
      appliedBeforeKill = true;
    } else if (stage === "sent-before-apply") {
      assert(boundary.response !== undefined, "the reply was never sent");
      const dropped = new DeviceCopy();
      dropped.position = phone.position;
      dropped.items = phone.items;
      dropped.install(boundary.response);
      assert.equal(dropped.position?.through, finish.version);
    }
    assert.equal(laptop.position?.through, baseline.through);
  } finally {
    if (worker.exitCode === null && worker.signalCode === null) worker.kill("SIGKILL");
    const result = await exited;
    workerSignal = result[1];
    spectator.close();
    if (provider !== null && stage === "before-commit") {
      if (providerContinues) provider.commit();
      else provider.db.exec("ROLLBACK");
    }
    provider?.close();
  }
  assert.equal(workerSignal, "SIGKILL");
  assert(delayedLive !== undefined);
  // The laptop's late old bytes are still well-formed and match its saved prefix.
  assert.equal(liveOverlay(laptop, oldAttachment, delayedLive), savedBody + liveOnlySuffix);
  assert.equal(liveOverlay(laptop, fixtureId(100_006), delayedLive), null);

  const reader = new SqliteRecord(path, shape, {
    readOnly: true, providerRun: replacementRecordId,
  });
  assert.equal(reader.db.prepare("PRAGMA integrity_check").get()?.integrity_check, "ok");
  const committed = providerContinues || (stage !== "before-write" && stage !== "before-commit");
  assert.equal(reader.cut().through, baseline.through + (committed ? 1 : 0));
  const reopenedPosition = reader.cut().through;
  const interim = new DeviceCopy();
  interim.install(reader.read(null));
  const survivingBody = interim.items.get(fixtureId(liveMessage))?.body;
  assert.equal(survivingBody, committed ? finish.body : savedBody);
  assert(!survivingBody.includes(liveOnlySuffix));
  checkOutcomes(operationPath);

  const recoverState: CrashResult["recoveredOpenItem"] =
    committed ? "finished" : shape === "provider" ? "provider-unknown" : "interrupted";
  let interruptedItems = 0;
  if (shape !== "provider") {
    // Reopen identifies every still-open item from the durable view. The live overlay held no authority.
    const open = [...interim.items.values()].filter(item => item.state === "open");
    interruptedItems = open.length;
    assert.equal(interruptedItems, committed ? 400 : 401);
    const restore = new SqliteRecord(path, shape, { storageIdentity: recordId });
    const interrupted: Fact[] = open.map((item, index) => ({
      ...item, body: "", operation: "interrupt", state: "interrupted", version: reopenedPosition + index + 1,
    }));
    restore.save(interrupted);
    restore.close();
  }
  let foldedTailRecoveryBytes: number | null = null;
  if (shape === "tail") {
    const folded = new DeviceCopy();
    folded.position = laptop.position;
    folded.items = laptop.items;
    const candidate = reader.read(folded.position, "folded");
    assert.equal(folded.install(candidate), "patch");
    const expectedCurrent = new DeviceCopy();
    expectedCurrent.install(reader.read(null));
    assert.equal(viewHash(folded.items.values()), viewHash(expectedCurrent.items.values()));
    foldedTailRecoveryBytes = inspectResponse(candidate).bytes;
  }
  const phoneReply = phone.install(reader.read(phone.position));
  const laptopResponse = reader.read(laptop.position);
  const laptopReply = laptop.install(laptopResponse);
  assert.equal(phone.position?.through, laptop.position?.through);
  assert.equal(viewHash(phone.items.values()), viewHash(laptop.items.values()));
  assert.equal(phone.items.get(fixtureId(liveMessage))?.state,
    recoverState === "provider-unknown" ? "open" : recoverState);
  const currentCut = reader.cut();
  const currentRecord = currentCut.record;
  if (shape !== "provider") assert(![...phone.items.values()].some(item => item.state === "open"));
  assert.equal(currentRecord === baseline.record, shape !== "provider");
  reader.close();

  return { shape, stage, signal: "SIGKILL", previousPosition: baseline.through, reopenedPosition, survivingBody,
    recoveredOpenItem: recoverState, phoneAppliedBeforeKill: appliedBeforeKill, priorRecord: baseline.record,
    currentRecord, phoneRecoveryReply: phoneReply, laptopRecoveryReply: laptopReply, agrees: true,
    laptopRecoveryBytes: inspectResponse(laptopResponse).bytes, foldedTailRecoveryBytes,
    savedOutcomeAfterCrash: "approval recorded from operation store, with unchanged synthetic effect count",
    providerContinuedAfterRouterKill: providerContinues,
    interruptedItems, appliedPositionAfterRecovery: currentCut.through,
    volatilePhonePreviewAndLateLaptopRefusal: true };
}

export async function runCrashes(outputDirectory: string, selected: readonly Shape[]): Promise<void> {
  function saveReceipt(result: CrashResult): void {
    const line = JSON.stringify(result);
    appendFileSync(join(outputDirectory, "crashes.jsonl"), line + "\n");
    console.log(line);
  }
  for (const shape of selected) {
    for (const stage of stages) {
      const result = await runCase(join(outputDirectory, `${shape}-${stage}`), shape, stage);
      saveReceipt(result);
    }
  }
  if (selected.includes("provider")) {
    saveReceipt(await runCase(join(outputDirectory, "provider-continued-after-router-kill"), "provider", "before-commit", true));
  }
}
