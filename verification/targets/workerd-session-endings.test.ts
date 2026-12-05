// Exercises how sessions end in a SQLite Durable Object: ended-since pages, an
// idle-ended enrollment's detachment, and an ended enrollment's sessions stored
// detached at once (R15, D111 Option A). Each applying request reopens the object.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { z } from "zod";
import {
  authenticateCommand,
  bindSessionCentral,
  command,
  endCause,
  endCommand,
  endedAt,
  enrollmentId,
  fixtureTime,
  idleEndTime,
  measuredRows,
  refusedStoreCommand,
  register,
  registerCommand,
  sessionId,
  type JsonValue,
  type Registered,
} from "./workerd-session-cases.ts";
import { WorkerdStorage, centralTestBundle } from "./workerd-storage.ts";

const orgId = sessionId(700);
const storedRowSchema = z.strictObject({
  sessionState: z.string(),
  attachmentGeneration: z.int().positive(),
  settledCause: z.string().nullable(),
  settledAt: z.string().nullable(),
});
const lookupStateSchema = z.object({ state: z.json() });

let central: WorkerdStorage;

before(async () => {
  central = await WorkerdStorage.start(centralTestBundle());
  bindSessionCentral(central);
});

after(async () => {
  await central?.close();
});

test("Workerd pages a machine's endings oldest first through a tied cursor", async () => {
  const object = "session-ended-since";
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  const sessions = [];
  for (const [index, agent] of ["tie-a", "tie-b", "later"].entries()) {
    sessions.push(await register(object, registerCommand(agent, 100 + index, 1 + index)));
  }
  for (const [index, session] of sessions.entries()) {
    const at = index < 2 ? 5 : 6;
    const target = {
      kind: "centralId" as const,
      sessionId: session.centralSessionId,
      attachmentGeneration: 1,
    };
    await command(object, endCommand(target), { now: fixtureTime + at });
  }
  const ending = (session: Registered, agentSessionId: string, at: number): JsonValue => ({
    centralSessionId: session.centralSessionId,
    agentSessionId,
    settlement: { state: "ended", cause: endCause, time: endedAt(at) },
  });
  const [tieA, tieB, later] = sessions;
  assert.ok(tieA !== undefined && tieB !== undefined && later !== undefined);
  const first = (
    await command(object, { kind: "endedSince", request: { since: endedAt(5), limit: 2 } })
  ).reply;
  assert.deepEqual(first, {
    sessions: [ending(tieA, "tie-a", 5), ending(tieB, "tie-b", 5)],
    next: { since: endedAt(5), after: tieB.centralSessionId },
  });
  const { next } = z
    .object({ next: z.strictObject({ since: z.string(), after: z.uuidv7() }) })
    .parse(first);
  const rest = (await command(object, { kind: "endedSince", request: { ...next, limit: 2 } }))
    .reply;
  assert.deepEqual(rest, { sessions: [ending(later, "later", 6)], next: null });
  assert.deepEqual(
    (await command(object, { kind: "endedSince", request: { since: endedAt(7) } })).reply,
    { sessions: [], next: null },
  );
});

test("Workerd detaches a session of an idle-ended enrollment at the stored time and can retry", async () => {
  const object = "session-terminal-idle";
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  const registered = await register(object, registerCommand("idle", 100, 1));
  const replacementId = sessionId(90);
  await command(
    object,
    { kind: "replaceIdleEnrollment", replacementId },
    { now: fixtureTime + 600_000 },
  );

  // Old enrollment loses all session authority at once.
  const oldLinkRead = await command(object, {
    kind: "facts",
    sessionId: registered.centralSessionId,
  });
  assert.deepEqual(oldLinkRead.reply, { state: "unavailable" });
  assert.ok(measuredRows(oldLinkRead) <= 3);
  const endById = endCommand({
    kind: "centralId",
    sessionId: registered.centralSessionId,
    attachmentGeneration: 1,
  });
  const endByAddress = endCommand({ kind: "address", agentSessionId: "idle" });
  assert.deepEqual((await command(object, endById)).reply, { result: "revoked" });
  assert.deepEqual(
    (await command(object, authenticateCommand(registered.centralSessionId, registered.secret)))
      .reply,
    { result: "revoked" },
  );

  // The replacement enrollment cannot end the detached identity or reuse its owned address.
  const asReplacement = { enrollment: replacementId, now: fixtureTime + 600_001 };
  assert.deepEqual((await command(object, endById, asReplacement)).reply, {
    result: "noSuchSession",
  });
  assert.deepEqual((await command(object, endByAddress, asReplacement)).reply, {
    result: "noSuchSession",
  });
  assert.deepEqual((await command(object, registerCommand("idle", 101, 2), asReplacement)).reply, {
    result: "alreadyRegistered",
  });

  // A write failure during enrollment detachment rolls back the physical row while keeping old authority disabled.
  const detachCommand = { kind: "settleEndedEnrollment", endedEnrollmentId: enrollmentId };
  const storedRowCommand = { kind: "storedRow", sessionId: registered.centralSessionId };
  const lookupCommand = {
    kind: "lookupById",
    requestedOrganization: orgId,
    sessionId: registered.centralSessionId,
  };
  await command(object, { kind: "failSessionUpdate" });
  await refusedStoreCommand(object, detachCommand, /^the store is unavailable$/, asReplacement);
  assert.deepEqual(storedRowSchema.parse((await command(object, storedRowCommand)).reply), {
    sessionState: "active",
    attachmentGeneration: 1,
    settledCause: null,
    settledAt: null,
  });
  assert.deepEqual(
    (await command(object, { kind: "facts", sessionId: registered.centralSessionId })).reply,
    { state: "unavailable" },
  );
  assert.deepEqual((await command(object, endById)).reply, { result: "revoked" });
  await command(object, { kind: "clearFailures" });

  // A healthy retry writes the detached row at generation 1 without terminal settlement, even after clock rollback.
  const afterClockRollback = { enrollment: replacementId, now: fixtureTime + 599_999 };
  assert.deepEqual((await command(object, detachCommand, afterClockRollback)).reply, {
    settled: true,
  });
  assert.deepEqual(
    storedRowSchema.parse((await command(object, storedRowCommand, afterClockRollback)).reply),
    {
      sessionState: "detached",
      attachmentGeneration: 1,
      settledCause: null,
      settledAt: null,
    },
  );
  assert.deepEqual(
    lookupStateSchema.parse((await command(object, lookupCommand, afterClockRollback)).reply).state,
    { state: "detached", at: idleEndTime },
  );
  assert.deepEqual((await command(object, endById, afterClockRollback)).reply, {
    result: "noSuchSession",
  });
  assert.deepEqual(
    (await command(object, registerCommand("idle", 101, 2), afterClockRollback)).reply,
    { result: "alreadyRegistered" },
  );
  const since = { kind: "endedSince", request: { since: endedAt(0) } };
  assert.deepEqual((await command(object, since, afterClockRollback)).reply, {
    sessions: [],
    next: null,
  });
});

test("Workerd stores an ended enrollment's sessions detached at once, never before registration", async () => {
  const object = "session-enrollment-settled";
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  const early = await register(object, registerCommand("early", 100, 1));
  const late = await register(object, registerCommand("late", 101, 2), {
    now: fixtureTime + 500_000,
  });
  // The enrollment ends by a clock that reads earlier than the late registration.
  const replacementId = sessionId(90);
  await command(
    object,
    { kind: "replaceIdleEnrollment", replacementId },
    { now: fixtureTime + 400_000 },
  );
  const asReplacement = { enrollment: replacementId, now: fixtureTime + 400_001 };

  await command(
    object,
    { kind: "settleEndedEnrollment", endedEnrollmentId: enrollmentId },
    asReplacement,
  );
  const listed = await command(
    object,
    { kind: "endedSince", request: { since: endedAt(0) } },
    asReplacement,
  );
  assert.deepEqual(listed.reply, { sessions: [], next: null });

  for (const session of [early, late]) {
    assert.deepEqual(
      storedRowSchema.parse(
        (
          await command(
            object,
            { kind: "storedRow", sessionId: session.centralSessionId },
            asReplacement,
          )
        ).reply,
      ),
      {
        sessionState: "detached",
        attachmentGeneration: 1,
        settledCause: null,
        settledAt: null,
      },
    );
  }

  const lookup = async (targetSessionId: string): Promise<JsonValue> =>
    lookupStateSchema.parse(
      (
        await command(
          object,
          { kind: "lookupById", requestedOrganization: orgId, sessionId: targetSessionId },
          asReplacement,
        )
      ).reply,
    ).state;
  assert.deepEqual(await lookup(early.centralSessionId), {
    state: "detached",
    at: endedAt(400_000),
  });
  assert.deepEqual(await lookup(late.centralSessionId), {
    state: "detached",
    at: endedAt(500_000),
  });

  // Repeat settlement stays idempotent across reopen.
  await command(
    object,
    { kind: "settleEndedEnrollment", endedEnrollmentId: enrollmentId },
    asReplacement,
  );
  assert.deepEqual(await lookup(early.centralSessionId), {
    state: "detached",
    at: endedAt(400_000),
  });
  assert.deepEqual(await lookup(late.centralSessionId), {
    state: "detached",
    at: endedAt(500_000),
  });
});
