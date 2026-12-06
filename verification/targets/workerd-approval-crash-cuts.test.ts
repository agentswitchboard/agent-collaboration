// V3 physical crash cuts on the Workerd approval witness: for each write
// family, the owning workerd process dies by OS SIGKILL with every write
// applied inside the open storage transaction, or after commit with the reply
// withheld. The first read is a read-only sqlite3 image of the Durable Object
// files before any workerd reopens them; a retry must reach the uncut control
// image, and a replay must write nothing.
import assert from "node:assert/strict";
import { realpathSync } from "node:fs";
import { mkdir, rm } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { createFileFixtureDirectory } from "../test-support/fixture-directory.ts";
import {
  comparableAcrossCopies,
  copyStore,
  killWorkerdAtCut,
  wholeStoreImage,
  withWorkerd,
} from "./workerd-approval-crash-cut.ts";
import {
  type ApprovalWitnessDispatch,
  type WitnessCrashCut,
  commandPath,
  committedResult,
  dueSchema,
  holder,
  hourMs,
  initializeApprovals,
  invokeApprovalWitness,
  personDecision,
  raiseRequest,
  stopRequest,
  typedResult,
  uuid,
} from "./workerd-approval-store-witness.ts";

const database = "approval-crash-cut";
/** Past the 60-day retention of an ended request. */
const retentionCutoffMs = 90 * 24 * hourMs;

interface Applied {
  readonly reply: unknown;
  readonly writes: number;
}

interface CrashFamily {
  readonly name: string;
  /** Commits the state the family's command applies to. */
  seed(central: ApprovalWitnessDispatch): Promise<void>;
  /** The family's one command; a retry or replay applies it again. */
  apply(central: ApprovalWitnessDispatch, crashCut?: WitnessCrashCut): Promise<Applied>;
}

const waiting = raiseRequest(1, "Crash cut");

async function raiseWaiting(central: ApprovalWitnessDispatch): Promise<void> {
  await initializeApprovals(central, database);
  const raised = await invokeApprovalWitness({
    central,
    database,
    command: { kind: "raise", holder, request: waiting },
  });
  assert.equal((typedResult(raised) as { kind: string }).kind, "receipt");
}

async function applied(
  central: ApprovalWitnessDispatch,
  command: Record<string, unknown>,
  atMs: number,
  crashCut: WitnessCrashCut | undefined,
): Promise<Applied> {
  const reply = await invokeApprovalWitness({
    central,
    database,
    atMs,
    command,
    ...(crashCut === undefined ? {} : { crashCut }),
  });
  return { reply: committedResult(reply), writes: reply.writes };
}

async function firstDue(
  central: ApprovalWitnessDispatch,
  cutoffMs: number,
): Promise<{ subject: string; occurrenceMs: number; effectiveDueMs: number } | undefined> {
  // Due rows answer outside the witness reply envelope.
  const due = dueSchema.parse(
    await central.dispatchJson(commandPath(database), {
      atMs: 0,
      command: { kind: "dueRows", cutoffMs, limit: 2 },
    }),
  );
  return due.rows[0];
}

const nothingDue: Applied = { reply: "nothing due", writes: 0 };

const families: readonly CrashFamily[] = [
  {
    name: "raise",
    seed: async (central) => initializeApprovals(central, database),
    apply: async (central, crashCut) =>
      applied(central, { kind: "raise", holder, request: waiting }, 0, crashCut),
  },
  {
    name: "decide",
    seed: raiseWaiting,
    apply: async (central, crashCut) =>
      applied(central, personDecision(waiting.requestId, uuid(5801), 1), 0, crashCut),
  },
  {
    name: "deadline",
    seed: raiseWaiting,
    apply: async (central, crashCut) => {
      const due = await firstDue(central, hourMs);
      if (due === undefined) return nothingDue;
      const command = { kind: "deadline", subject: due.subject, deadlineMs: hourMs };
      return applied(central, command, hourMs, crashCut);
    },
  },
  {
    name: "stop marker",
    seed: async (central) => initializeApprovals(central, database),
    apply: async (central, crashCut) => {
      const request = stopRequest(raiseRequest(2, "Never raised"));
      return applied(central, { kind: "stop", holder, request }, 0, crashCut);
    },
  },
  {
    name: "erasure",
    seed: async (central) => {
      await raiseWaiting(central);
      const stopped = await invokeApprovalWitness({
        central,
        database,
        command: { kind: "stop", holder, request: stopRequest(waiting) },
      });
      assert.equal((typedResult(stopped) as { kind: string }).kind, "stands");
    },
    apply: async (central, crashCut) => {
      const due = await firstDue(central, retentionCutoffMs);
      if (due === undefined) return nothingDue;
      const command = { kind: "dueWork", subject: due.subject, occurrenceMs: due.occurrenceMs };
      return applied(central, command, due.effectiveDueMs, crashCut);
    },
  },
  {
    name: "retirement",
    seed: async (central) => {
      await initializeApprovals(central, database);
      for (const ordinal of [1, 2, 3]) {
        const request = raiseRequest(ordinal, "Outstanding");
        committedResult(
          await invokeApprovalWitness({
            central,
            database,
            command: { kind: "raise", holder, request },
          }),
        );
      }
    },
    apply: async (central, crashCut) => applied(central, { kind: "retire", holder }, 0, crashCut),
  },
];

async function verifyCrashCut(family: CrashFamily, cut: WitnessCrashCut): Promise<void> {
  // Workerd persistence roots must be canonical and owner-private.
  const root = realpathSync(createFileFixtureDirectory("workerd-crash-cut"));
  const store = join(root, "store");
  const control = join(root, "control");
  try {
    // Arrange: the closed pre-image and an uncut control's post-image.
    await mkdir(store, { mode: 0o700 });
    await withWorkerd(store, family.seed);
    const preImage = await wholeStoreImage(store);
    await copyStore(store, control);
    const controlled = await withWorkerd(control, async (central) => family.apply(central));
    assert.ok(controlled.writes > 0, `${family.name} must write`);
    const postImage = comparableAcrossCopies(await wholeStoreImage(control), preImage);
    assert.notEqual(comparableAcrossCopies(preImage, preImage), postImage);

    // Act: the owning workerd dies at the cut.
    await killWorkerdAtCut(store, cut, async (central) => family.apply(central, cut));

    // Assert: the first read, before any workerd reopens the store.
    const firstRead = await wholeStoreImage(store);
    if (cut === "beforeCommit") assert.equal(firstRead, preImage);
    else assert.equal(comparableAcrossCopies(firstRead, preImage), postImage);

    // A retry reaches exactly the control image; a replay writes nothing.
    const retried = await withWorkerd(store, async (central) => family.apply(central));
    const retriedImage = await wholeStoreImage(store);
    if (cut === "beforeCommit") {
      assert.equal(retried.writes, controlled.writes);
      const comparableReply = (reply: unknown): string =>
        comparableAcrossCopies(JSON.stringify(reply), preImage);
      assert.equal(comparableReply(retried.reply), comparableReply(controlled.reply));
    } else {
      assert.equal(retried.writes, 0, `${family.name} retry wrote again`);
      assert.equal(retriedImage, firstRead);
    }
    assert.equal(comparableAcrossCopies(retriedImage, preImage), postImage);
    const replayed = await withWorkerd(store, async (central) => family.apply(central));
    assert.equal(replayed.writes, 0, `${family.name} replay wrote`);
    assert.equal(await wholeStoreImage(store), retriedImage);
    console.log(`${family.name} ${cut}: first read matched, retry ${retried.writes} writes`);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

for (const family of families)
  for (const cut of ["beforeCommit", "afterCommit"] as const)
    test(`Workerd ${family.name} keeps the exact image across SIGKILL ${cut}`, async (): Promise<void> => {
      await verifyCrashCut(family, cut);
    });
