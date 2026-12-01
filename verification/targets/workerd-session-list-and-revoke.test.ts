// Exercises owner revocation, bound-session lookup, paged listing, and V2 10k-actor
// query ceilings (including dropped-index controls) on Durable Object SQLite.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { z } from "zod";
import { WorkerdStorage, centralTestBundle } from "./workerd-storage.ts";

const fixtureTime = Date.parse("2026-11-22T10:00:00.000Z");
const dayMs = 24 * 60 * 60 * 1_000;
const sessionId = (number: number): string =>
  `019ac1c0-0000-7000-8000-${number.toString(16).padStart(12, "0")}`;
const machineId = sessionId(1);
const enrollmentId = sessionId(2);
const otherMachineId = sessionId(20);
const otherEnrollmentId = sessionId(21);
const orgId = sessionId(700);
const foreignOrgId = sessionId(701);

const jsonSchema = z.json();
type JsonValue = z.infer<typeof jsonSchema>;

const responseSchema = z.strictObject({
  reply: jsonSchema,
  reads: z.array(
    z.strictObject({ statement: z.enum(["address", "other"]), rowsRead: z.int().nonnegative() }),
  ),
});
const reservationSchema = z.strictObject({
  result: z.literal("reserved"),
  sessionId: z.uuidv7(),
  secret: z.string(),
  reservedUntil: z.string(),
});
const listPageSchema = z.strictObject({
  result: z.literal("ok"),
  sessions: z.array(
    z.strictObject({
      sessionId: z.uuidv7(),
      address: z.strictObject({ machineId: z.string(), sessionId: z.string() }),
      enrollmentId: z.string(),
      agentProgram: z.string(),
      kind: jsonSchema,
      creator: jsonSchema,
      state: jsonSchema,
      boundAt: z.string(),
    }),
  ),
  nextCursor: jsonSchema.nullable(),
});

type SessionResponse = z.infer<typeof responseSchema>;
type ListPage = z.infer<typeof listPageSchema>;

let central: WorkerdStorage;

before(async () => {
  central = await WorkerdStorage.start(centralTestBundle());
});

after(async () => {
  await central?.close();
});

interface CaseOptions {
  readonly now?: number;
  readonly machine?: string;
  readonly enrollment?: string;
  readonly reopen?: boolean;
  readonly organization?: string;
}

async function fetchCase(
  object: string,
  operation: "sessions" | "crash",
  body: JsonValue,
): Promise<Response> {
  return fetch(`${central.origin}/test-support/storage/${object}/${operation}`, {
    method: "POST",
    headers: { "x-case-migrator": JSON.stringify("sessions") },
    body: JSON.stringify(body),
  });
}

async function command(
  object: string,
  input: JsonValue,
  options: CaseOptions = {},
): Promise<SessionResponse> {
  const scopedObject = [options.organization ?? orgId, object].join(".");
  const response = await fetchCase(scopedObject, "sessions", {
    machineId: options.machine ?? machineId,
    enrollmentId: options.enrollment ?? enrollmentId,
    nowMs: options.now ?? fixtureTime,
    command: input,
  });
  assert.equal(response.status, 200, await response.clone().text());
  if (options.reopen ?? true) {
    const crash = await fetchCase(scopedObject, "crash", null);
    assert.equal(crash.ok, false);
    await crash.text();
  }
  return responseSchema.parse(await response.json());
}

function createCommand(
  operation: number,
  candidate: number,
  secretSeed: number,
  creator: JsonValue = { kind: "routerOperator" },
  sessionKind: JsonValue = { kind: "ordinary" },
): JsonValue {
  return {
    kind: "create",
    request: {
      operationId: sessionId(operation),
      attempt: 1,
      creator,
      agentProgram: "codex",
      sessionKind,
    },
    candidateId: sessionId(candidate),
    secretSeed,
  };
}

function bindCommand(session: string, harnessSessionId: string, secret: string): JsonValue {
  return { kind: "bind", request: { sessionId: session, harnessSessionId, secret } };
}

function listCommand(
  scope: JsonValue,
  mode: "lastThirtyDays" | "all",
  pageSize: number,
  cursor?: JsonValue,
): JsonValue {
  return {
    kind: "listSessions",
    requestedOrganization: orgId,
    request: cursor === undefined ? { scope, mode, pageSize } : { scope, mode, pageSize, cursor },
  };
}

function totalRowsRead(response: SessionResponse): number {
  assert.ok(response.reads.length > 0, "expected measured DO reads");
  return response.reads.reduce((total, item) => total + item.rowsRead, 0);
}

async function revokeByTarget(
  object: string,
  target: JsonValue,
  now: number,
  requestedOrganization = orgId,
): Promise<SessionResponse> {
  return command(object, { kind: "revoke", requestedOrganization, target }, { now });
}

test("Workerd owner revoke settles Reserved to Abandoned and rejects foreign org", async () => {
  const object = "session-owner-revoke-reserved";
  await command(object, { kind: "seed", unrelatedSessions: 0 });

  const wrongOrg = await revokeByTarget(
    object,
    { kind: "centralId", sessionId: sessionId(999) },
    fixtureTime,
    foreignOrgId,
  );
  assert.deepEqual(wrongOrg, { reply: { result: "revoked" }, reads: [] });

  const reserved = reservationSchema.parse(
    (await command(object, createCommand(10, 100, 1))).reply,
  );
  const lookupBefore = await command(object, {
    kind: "lookupById",
    requestedOrganization: orgId,
    sessionId: reserved.sessionId,
  });
  assert.equal(lookupBefore.reply, null);

  const settled = await revokeByTarget(
    object,
    { kind: "centralId", sessionId: reserved.sessionId },
    fixtureTime + 5,
  );
  const expectedSettlement = {
    state: "abandoned",
    cause: { kind: "revoked" },
    time: "2026-11-22T10:00:00.005Z",
  };
  assert.deepEqual(settled.reply, {
    result: "settled",
    sessionId: reserved.sessionId,
    machineId,
    settlement: expectedSettlement,
  });

  const repeated = await revokeByTarget(
    object,
    { kind: "centralId", sessionId: reserved.sessionId },
    fixtureTime + 9,
  );
  assert.deepEqual(repeated.reply, { result: "alreadySettled", settlement: expectedSettlement });

  const expired = reservationSchema.parse(
    (await command(object, createCommand(12, 102, 3), { now: fixtureTime + 100 })).reply,
  );
  const expiredReply = (
    await revokeByTarget(
      object,
      { kind: "centralId", sessionId: expired.sessionId },
      fixtureTime + 600_100,
    )
  ).reply;
  assert.deepEqual(expiredReply, {
    result: "alreadySettled",
    settlement: {
      state: "abandoned",
      cause: { kind: "timeRanOut" },
      time: "2026-11-22T10:10:00.100Z",
    },
  });
  const afterRollback = (
    await revokeByTarget(
      object,
      { kind: "centralId", sessionId: expired.sessionId },
      fixtureTime + 500_000,
    )
  ).reply;
  assert.deepEqual(afterRollback, expiredReply);
});

test("Workerd owner revoke by bound address retains R4/R14 lookup records", async () => {
  const object = "session-owner-revoke-active";
  await command(object, { kind: "seed", unrelatedSessions: 0 });

  const active = reservationSchema.parse(
    (await command(object, createCommand(11, 101, 2), { now: fixtureTime + 10 })).reply,
  );
  const address = { machineId, sessionId: "do-revoke-addr" };
  await command(object, bindCommand(active.sessionId, address.sessionId, active.secret), {
    now: fixtureTime + 20,
  });

  const revoked = await revokeByTarget(object, { kind: "address", address }, fixtureTime + 30);
  assert.deepEqual(revoked.reply, {
    result: "settled",
    sessionId: active.sessionId,
    machineId,
    settlement: {
      state: "ended",
      cause: { kind: "revoked" },
      time: "2026-11-22T10:00:00.030Z",
    },
  });

  const byId = (
    await command(object, {
      kind: "lookupById",
      requestedOrganization: orgId,
      sessionId: active.sessionId,
    })
  ).reply;
  const byAddress = (
    await command(object, { kind: "lookupByAddress", requestedOrganization: orgId, address })
  ).reply;
  assert.deepEqual(byId, byAddress);
  assert.deepEqual(byId, {
    sessionId: active.sessionId,
    address,
    enrollmentId,
    agentProgram: "codex",
    kind: { kind: "ordinary" },
    creator: { kind: "operator" },
    state: { state: "ended", cause: { kind: "revoked" }, at: "2026-11-22T10:00:00.030Z" },
    boundAt: "2026-11-22T10:00:00.020Z",
  });

  const crossOrg = await command(object, {
    kind: "lookupByAddress",
    requestedOrganization: foreignOrgId,
    address,
  });
  assert.deepEqual(crossOrg, { reply: null, reads: [] });
});

interface WalkFixture {
  readonly oldId: string;
  readonly delegateId: string;
  readonly parentId: string;
  readonly machineBSessionId: string;
  readonly preWalkIds: ReadonlySet<string>;
  /** A Reserved session that is never bound; R8 says it is never listed. */
  readonly unboundId: string;
  /** A reservation revoked before it was bound, settled Abandoned; R8 never lists it either. */
  readonly abandonedId: string;
  readonly concurrentLow: { readonly sessionId: string; readonly secret: string };
  readonly concurrentHigh: { readonly sessionId: string; readonly secret: string };
}

/** Reserves a session and revokes it before it is bound, which settles it Abandoned. */
async function seedAbandonedReservation(object: string): Promise<string> {
  const abandoned = reservationSchema.parse(
    (await command(object, createCommand(63, 110, 13))).reply,
  );
  const settled = await revokeByTarget(
    object,
    { kind: "centralId", sessionId: abandoned.sessionId },
    fixtureTime + 120,
  );
  assert.deepEqual(settled.reply, {
    result: "settled",
    sessionId: abandoned.sessionId,
    machineId,
    settlement: {
      state: "abandoned",
      cause: { kind: "revoked" },
      time: "2026-11-22T10:00:00.120Z",
    },
  });
  return abandoned.sessionId;
}

async function seedWalkFixture(object: string): Promise<WalkFixture> {
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  await command(object, {
    kind: "addMachine",
    machineId: otherMachineId,
    enrollmentId: otherEnrollmentId,
    requestId: sessionId(22),
  });
  const oldId = sessionId(50);
  await command(object, {
    kind: "seedOldSession",
    sessionId: oldId,
    operationId: sessionId(51),
    harnessSessionId: "do-old-31d",
    boundAt: "2026-10-22T09:59:59.000Z",
    reservedUntil: "2026-10-22T10:10:00.000Z",
  });

  const concurrentLow = reservationSchema.parse(
    (await command(object, createCommand(60, 100, 1))).reply,
  );
  const preWalkIds = new Set<string>();
  let parent: { sessionId: string; secret: string } | undefined;
  for (let index = 0; index < 4; index += 1) {
    const res = reservationSchema.parse(
      (await command(object, createCommand(70 + index, 101 + index, 2 + index))).reply,
    );
    await command(object, bindCommand(res.sessionId, `do-tie-${index}`, res.secret), {
      now: fixtureTime + 100,
    });
    if (index === 0) parent = res;
    preWalkIds.add(res.sessionId);
  }
  assert.ok(parent !== undefined);
  const concurrentHigh = reservationSchema.parse(
    (await command(object, createCommand(61, 106, 9))).reply,
  );
  const unbound = reservationSchema.parse(
    (await command(object, createCommand(62, 107, 10))).reply,
  );
  const abandonedId = await seedAbandonedReservation(object);

  const delegate = reservationSchema.parse(
    (
      await command(
        object,
        createCommand(
          80,
          108,
          11,
          {
            kind: "session",
            sessionId: parent.sessionId,
            presented: { kind: "secret", secret: parent.secret },
          },
          { kind: "delegate", parent: parent.sessionId },
        ),
        { now: fixtureTime + 150 },
      )
    ).reply,
  );
  await command(object, bindCommand(delegate.sessionId, "do-delegate", delegate.secret), {
    now: fixtureTime + 200,
  });
  preWalkIds.add(delegate.sessionId);

  const machineB = reservationSchema.parse(
    (
      await command(object, createCommand(90, 109, 12), {
        machine: otherMachineId,
        enrollment: otherEnrollmentId,
        now: fixtureTime + 110,
      })
    ).reply,
  );
  await command(object, bindCommand(machineB.sessionId, "do-machine-b", machineB.secret), {
    machine: otherMachineId,
    enrollment: otherEnrollmentId,
    now: fixtureTime + 150,
  });
  preWalkIds.add(machineB.sessionId);

  return {
    oldId,
    delegateId: delegate.sessionId,
    parentId: parent.sessionId,
    machineBSessionId: machineB.sessionId,
    preWalkIds,
    unboundId: unbound.sessionId,
    abandonedId,
    concurrentLow,
    concurrentHigh,
  };
}

async function finishListWalk(object: string, initial: ListPage): Promise<string[]> {
  const seen = initial.sessions.map((row) => row.sessionId);
  let cursor: JsonValue | null = initial.nextCursor;
  while (cursor !== null) {
    const next = listPageSchema.parse(
      (
        await command(object, listCommand({ kind: "organization" }, "lastThirtyDays", 2, cursor), {
          now: fixtureTime + 500 + 5 * dayMs,
        })
      ).reply,
    );
    seen.push(...next.sessions.map((row) => row.sessionId));
    cursor = next.nextCursor;
  }
  return seen;
}

test("Workerd list_sessions enforces 30d window, ties, concurrent binds, cursor checks, and revocation", async () => {
  const object = "session-list-walk";
  const seeded = await seedWalkFixture(object);

  const page1 = listPageSchema.parse(
    (
      await command(object, listCommand({ kind: "organization" }, "lastThirtyDays", 2), {
        now: fixtureTime + 500,
      })
    ).reply,
  );
  const [firstRow, secondRow] = page1.sessions;
  assert.ok(firstRow !== undefined && secondRow !== undefined && page1.nextCursor !== null);
  assert.equal(firstRow.sessionId, seeded.delegateId);
  assert.deepEqual(firstRow.kind, { kind: "delegate", parent: seeded.parentId });
  assert.equal(secondRow.sessionId, seeded.machineBSessionId);

  const mismatch = await command(
    object,
    listCommand({ kind: "machine", machineId }, "lastThirtyDays", 2, page1.nextCursor),
    { now: fixtureTime + 500 },
  );
  assert.deepEqual(mismatch, { reply: { result: "cursorMismatch" }, reads: [] });

  await command(
    object,
    bindCommand(seeded.concurrentLow.sessionId, "do-conc-low", seeded.concurrentLow.secret),
    { now: fixtureTime + 100 },
  );
  await command(
    object,
    bindCommand(seeded.concurrentHigh.sessionId, "do-conc-high", seeded.concurrentHigh.secret),
    { now: fixtureTime + 100 },
  );

  const seen = await finishListWalk(object, page1);
  assert.equal(seen.length, new Set(seen).size, "walk must never duplicate sessions");
  for (const expectedId of seeded.preWalkIds) {
    assert.ok(seen.includes(expectedId), `missing pre-walk session ${expectedId}`);
  }
  assert.ok(!seen.includes(seeded.oldId), "31-day-old session must be excluded from default list");
  assert.ok(!seen.includes(seeded.unboundId), "an unbound session must never be listed (R8)");
  assert.ok(!seen.includes(seeded.abandonedId), "an abandoned session must never be listed (R8)");

  const allPage = listPageSchema.parse(
    (
      await command(object, listCommand({ kind: "organization" }, "all", 100), {
        now: fixtureTime + 500,
      })
    ).reply,
  );
  assert.ok(allPage.sessions.some((row) => row.sessionId === seeded.oldId));
  for (const boundId of seeded.preWalkIds) {
    assert.ok(
      allPage.sessions.some((row) => row.sessionId === boundId),
      `bound session ${boundId} missing from the all list`,
    );
  }
  for (const [neverListed, label] of [
    [seeded.unboundId, "an unbound"],
    [seeded.abandonedId, "an abandoned"],
  ] as const) {
    assert.ok(
      allPage.sessions.every((row) => row.sessionId !== neverListed),
      `${label} session must never be listed by the all list (R8)`,
    );
  }

  await command(
    object,
    { kind: "replaceIdleEnrollment", replacementId: sessionId(90) },
    { now: fixtureTime + 1_000 },
  );
  const afterReplace = listPageSchema.parse(
    (
      await command(object, listCommand({ kind: "organization" }, "lastThirtyDays", 100), {
        now: fixtureTime + 2_000,
      })
    ).reply,
  );
  // Presence first, so the state loop below cannot pass over an empty or shrunken list.
  for (const boundId of seeded.preWalkIds) {
    assert.ok(
      afterReplace.sessions.some((row) => row.sessionId === boundId),
      `pre-revocation session ${boundId} missing after the enrollment was replaced`,
    );
  }
  assert.ok(
    afterReplace.sessions.some((row) => row.address.machineId === machineId),
    "the replaced machine must still list its ended sessions",
  );
  for (const row of afterReplace.sessions) {
    assert.deepEqual(
      row.state,
      row.address.machineId === machineId
        ? { state: "ended", cause: { kind: "machineRevoked" }, at: "2026-11-22T10:00:01.000Z" }
        : { state: "active" },
    );
  }
});

async function measureListPage(
  object: string,
  scope: JsonValue,
  pageSize: number,
  cursor?: JsonValue,
): Promise<{ readonly page: ListPage; readonly rowsRead: number }> {
  const response = await command(object, listCommand(scope, "lastThirtyDays", pageSize, cursor));
  const page = listPageSchema.parse(response.reply);
  assert.equal(page.sessions.length, pageSize);
  return { page, rowsRead: totalRowsRead(response) };
}

test("Workerd V2 list queries stay within 10,000-actor ceilings and fail when indexes are dropped", async (context) => {
  const object = "session-list-budget-10k";
  await command(object, { kind: "seed", unrelatedSessions: 0 }, { reopen: false });
  await command(object, { kind: "seedListBudget", otherMachineId, otherEnrollmentId });

  const orgScope = { kind: "organization" };
  const machineScope = { kind: "machine", machineId };
  const orgFirst = await measureListPage(object, orgScope, 25);
  assert.ok(orgFirst.page.nextCursor !== null);
  const orgNext = await measureListPage(object, orgScope, 25, orgFirst.page.nextCursor);
  const machineFirst = await measureListPage(object, machineScope, 25);
  assert.ok(machineFirst.page.nextCursor !== null);
  const machineNext = await measureListPage(object, machineScope, 5, machineFirst.page.nextCursor);

  context.diagnostic(
    `10k DO rowsRead: org first/next=${orgFirst.rowsRead}/${orgNext.rowsRead}; machine first(25)/next(5)=${machineFirst.rowsRead}/${machineNext.rowsRead}`,
  );
  const page25Ceiling = 45;
  const page5Ceiling = 15;
  assert.ok(orgFirst.rowsRead <= page25Ceiling && orgNext.rowsRead <= page25Ceiling);
  assert.ok(machineFirst.rowsRead <= page25Ceiling && machineNext.rowsRead <= page5Ceiling);

  await command(object, { kind: "dropListIndexes" });
  const orgUnindexed = await measureListPage(object, orgScope, 25);
  const machineUnindexed = await measureListPage(object, machineScope, 25);
  context.diagnostic(
    `10k DO unindexed controls: org=${orgUnindexed.rowsRead}, machine=${machineUnindexed.rowsRead}`,
  );
  assert.ok(orgUnindexed.rowsRead > page25Ceiling * 10);
  assert.ok(machineUnindexed.rowsRead > page25Ceiling * 10);
});
