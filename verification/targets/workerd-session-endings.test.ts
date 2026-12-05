// Exercises how sessions end or detach in a SQLite Durable Object: ended-since
// pages, an idle-ended enrollment's detachment and retry, and an ended
// enrollment's sessions stored detached at once (D111, R15). Each applying
// request reopens the object.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { z } from "zod";
import {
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

  const oldLinkRead = await command(object, {
    kind: "facts",
    sessionId: registered.centralSessionId,
  });
  assert.deepEqual(oldLinkRead.reply, { state: "unavailable" });
  assert.ok(measuredRows(oldLinkRead) <= 3);
  const end = endCommand({
    kind: "centralId",
    sessionId: registered.centralSessionId,
    attachmentGeneration: 1,
  });
  assert.deepEqual((await command(object, end)).reply, { result: "revoked" });

  // Replacement enrollment has no session End authority merely through enrollment
  // and cannot register a second identity at the owned address.
  const asReplacement = { enrollment: replacementId, now: fixtureTime + 600_001 };
  assert.deepEqual((await command(object, end, asReplacement)).reply, {
    result: "noSuchSession",
  });
  assert.deepEqual((await command(object, registerCommand("idle", 101, 2), asReplacement)).reply, {
    result: "alreadyRegistered",
  });

  const settle = { kind: "settleEndedEnrollment", endedEnrollmentId: enrollmentId };
  await command(object, { kind: "failSessionUpdate" });
  await refusedStoreCommand(object, settle, /^the store is unavailable$/, asReplacement);
  // With the write failure the physical row stays active, while the previous
  // enrollment still has no authority.
  assert.deepEqual(
    (await command(object, { kind: "storedRow", sessionId: registered.centralSessionId })).reply,
    {
      sessionState: "active",
      attachmentGeneration: 1,
      settledCause: null,
      settledAt: null,
    },
  );
  assert.deepEqual(
    (await command(object, { kind: "facts", sessionId: registered.centralSessionId })).reply,
    { state: "unavailable" },
  );
  assert.deepEqual((await command(object, end)).reply, { result: "revoked" });
  await command(object, { kind: "clearFailures" });

  const afterClockRollback = { enrollment: replacementId, now: fixtureTime + 599_999 };
  assert.deepEqual((await command(object, settle, afterClockRollback)).reply, {
    settled: true,
  });
  assert.deepEqual(
    (
      await command(
        object,
        { kind: "storedRow", sessionId: registered.centralSessionId },
        afterClockRollback,
      )
    ).reply,
    {
      sessionState: "detached",
      attachmentGeneration: 1,
      settledCause: null,
      settledAt: null,
    },
  );
  const lookup = await command(
    object,
    {
      kind: "lookupById",
      requestedOrganization: orgId,
      sessionId: registered.centralSessionId,
    },
    afterClockRollback,
  );
  assert.deepEqual(z.object({ state: z.json() }).parse(lookup.reply).state, {
    state: "detached",
    at: idleEndTime,
  });
  assert.deepEqual((await command(object, end, afterClockRollback)).reply, {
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

  for (const [session, expectedAt] of [
    [early, endedAt(400_000)],
    [late, endedAt(500_000)],
  ] as const) {
    assert.deepEqual(
      (
        await command(
          object,
          { kind: "storedRow", sessionId: session.centralSessionId },
          asReplacement,
        )
      ).reply,
      {
        sessionState: "detached",
        attachmentGeneration: 1,
        settledCause: null,
        settledAt: null,
      },
    );
    const lookup = await command(
      object,
      {
        kind: "lookupById",
        requestedOrganization: orgId,
        sessionId: session.centralSessionId,
      },
      asReplacement,
    );
    assert.deepEqual(z.object({ state: z.json() }).parse(lookup.reply).state, {
      state: "detached",
      at: expectedAt,
    });
  }
  const listed = await command(
    object,
    { kind: "endedSince", request: { since: endedAt(0) } },
    asReplacement,
  );
  assert.deepEqual(listed.reply, { sessions: [], next: null });
});
