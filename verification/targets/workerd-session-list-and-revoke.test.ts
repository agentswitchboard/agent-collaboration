// Exercises owner revocation, registered-session lookup, paged listing, and V2 10k-actor
// query ceilings (including dropped-index controls) on Durable Object SQLite.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { z } from "zod";
import { registeredSchema, type Registered } from "./workerd-session-cases.ts";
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
const fixtureWorkspace = sessionId(0x8f0);

const jsonSchema = z.json();
type JsonValue = z.infer<typeof jsonSchema>;

const responseSchema = z.strictObject({
  reply: jsonSchema,
  reads: z.array(
    z.strictObject({ statement: z.enum(["address", "other"]), rowsRead: z.int().nonnegative() }),
  ),
});
const listPageSchema = z.strictObject({
  result: z.literal("ok"),
  sessions: z.array(
    z.strictObject({
      sessionId: z.uuidv7(),
      address: z.strictObject({ machineId: z.string(), sessionId: z.string() }),
      enrollmentId: z.string(),
      workspaceId: z.uuidv7(),
      agentProgram: z.string(),
      kind: jsonSchema,
      creator: jsonSchema,
      state: jsonSchema,
      registeredAt: z.string(),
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

function registerCommand(
  agentSessionId: string,
  candidate: number,
  secretSeed: number,
  creator: JsonValue = { kind: "routerOperator" },
  sessionKind: JsonValue = { kind: "ordinary" },
): JsonValue {
  const delegate = z.object({ kind: z.string() }).parse(sessionKind).kind === "delegate";
  return {
    kind: "register",
    request: {
      agentSessionId,
      workspaceId: delegate ? null : fixtureWorkspace,
      creator,
      agentProgram: "codex",
      sessionKind,
      mode: { kind: "initial" },
    },
    candidateId: sessionId(candidate),
    secretSeed,
  };
}

async function register(
  object: string,
  input: JsonValue,
  options: CaseOptions = {},
): Promise<Registered> {
  return registeredSchema.parse((await command(object, input, options)).reply);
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

test("Workerd owner revoke settles an active session once and rejects a foreign org", async () => {
  const object = "session-owner-revoke-by-id";
  await command(object, { kind: "seed", unrelatedSessions: 0 });

  const wrongOrg = await revokeByTarget(
    object,
    { kind: "centralId", sessionId: sessionId(999) },
    fixtureTime,
    foreignOrgId,
  );
  assert.deepEqual(wrongOrg, { reply: { result: "revoked" }, reads: [] });
  assert.deepEqual(
    (await revokeByTarget(object, { kind: "centralId", sessionId: sessionId(999) }, fixtureTime))
      .reply,
    { result: "noSuchSession" },
  );

  const registered = await register(object, registerCommand("do-revoke-id", 100, 1));
  const lookupBefore = await command(object, {
    kind: "lookupById",
    requestedOrganization: orgId,
    sessionId: registered.centralSessionId,
  });
  assert.deepEqual(z.object({ state: jsonSchema }).parse(lookupBefore.reply).state, {
    state: "active",
  });

  const target = { kind: "centralId", sessionId: registered.centralSessionId };
  const settled = await revokeByTarget(object, target, fixtureTime + 5);
  const expectedSettlement = {
    state: "ended",
    cause: { kind: "revoked" },
    time: "2026-11-22T10:00:00.005Z",
  };
  assert.deepEqual(settled.reply, {
    result: "settled",
    sessionId: registered.centralSessionId,
    machineId,
    settlement: expectedSettlement,
  });
  const repeated = await revokeByTarget(object, target, fixtureTime + 9);
  assert.deepEqual(repeated.reply, { result: "alreadySettled", settlement: expectedSettlement });
  const afterRollback = await revokeByTarget(object, target, fixtureTime + 1);
  assert.deepEqual(afterRollback.reply, repeated.reply);
});

test("Workerd owner revoke by address retains R4/R14 lookup records", async () => {
  const object = "session-owner-revoke-active";
  await command(object, { kind: "seed", unrelatedSessions: 0 });

  const address = { machineId, sessionId: "do-revoke-addr" };
  const active = await register(object, registerCommand(address.sessionId, 101, 2), {
    now: fixtureTime + 20,
  });
  assert.deepEqual(active.address, address);

  const revoked = await revokeByTarget(object, { kind: "address", address }, fixtureTime + 30);
  assert.deepEqual(revoked.reply, {
    result: "settled",
    sessionId: active.centralSessionId,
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
      sessionId: active.centralSessionId,
    })
  ).reply;
  const byAddress = (
    await command(object, { kind: "lookupByAddress", requestedOrganization: orgId, address })
  ).reply;
  assert.deepEqual(byId, byAddress);
  assert.deepEqual(byId, {
    sessionId: active.centralSessionId,
    address,
    enrollmentId,
    workspaceId: fixtureWorkspace,
    agentProgram: "codex",
    kind: { kind: "ordinary" },
    creator: { kind: "operator" },
    state: { state: "ended", cause: { kind: "revoked" }, at: "2026-11-22T10:00:00.030Z" },
    registeredAt: "2026-11-22T10:00:00.020Z",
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
    agentSessionId: "do-old-31d",
    registeredAt: "2026-10-22T09:59:59.000Z",
  });

  const preWalkIds = new Set<string>();
  let parent: Registered | undefined;
  for (let index = 0; index < 4; index += 1) {
    const registered = await register(
      object,
      registerCommand(`do-tie-${index}`, 101 + index, 2 + index),
      { now: fixtureTime + 100 },
    );
    if (index === 0) parent = registered;
    preWalkIds.add(registered.centralSessionId);
  }
  assert.ok(parent !== undefined);

  const delegate = await register(
    object,
    registerCommand(
      "do-delegate",
      108,
      11,
      {
        kind: "session",
        sessionId: parent.centralSessionId,
        presented: { kind: "secret", secret: parent.secret },
      },
      { kind: "delegate", parent: parent.centralSessionId },
    ),
    { now: fixtureTime + 150 },
  );
  preWalkIds.add(delegate.centralSessionId);

  const machineB = await register(object, registerCommand("do-machine-b", 109, 12), {
    machine: otherMachineId,
    enrollment: otherEnrollmentId,
    now: fixtureTime + 110,
  });
  assert.deepEqual(machineB.address, { machineId: otherMachineId, sessionId: "do-machine-b" });
  preWalkIds.add(machineB.centralSessionId);

  return {
    oldId,
    delegateId: delegate.centralSessionId,
    parentId: parent.centralSessionId,
    machineBSessionId: machineB.centralSessionId,
    preWalkIds,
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

test("Workerd list_sessions enforces 30d window, ties, concurrent registers, cursor checks, and revocation", async () => {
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
  assert.equal(firstRow.workspaceId, fixtureWorkspace);
  assert.equal(secondRow.sessionId, seeded.machineBSessionId);

  const mismatch = await command(
    object,
    listCommand({ kind: "machine", machineId }, "lastThirtyDays", 2, page1.nextCursor),
    { now: fixtureTime + 500 },
  );
  assert.deepEqual(mismatch, { reply: { result: "cursorMismatch" }, reads: [] });

  // Sessions registered while the walk is under way never repeat a row.
  await register(object, registerCommand("do-conc-low", 100, 1), { now: fixtureTime + 100 });
  await register(object, registerCommand("do-conc-high", 106, 9), { now: fixtureTime + 300 });

  const seen = await finishListWalk(object, page1);
  assert.equal(seen.length, new Set(seen).size, "walk must never duplicate sessions");
  for (const expectedId of seeded.preWalkIds) {
    assert.ok(seen.includes(expectedId), `missing pre-walk session ${expectedId}`);
  }
  assert.ok(!seen.includes(seeded.oldId), "31-day-old session must be excluded from default list");

  const allPage = listPageSchema.parse(
    (
      await command(object, listCommand({ kind: "organization" }, "all", 100), {
        now: fixtureTime + 500,
      })
    ).reply,
  );
  assert.ok(allPage.sessions.some((row) => row.sessionId === seeded.oldId));
  for (const registeredId of seeded.preWalkIds) {
    assert.ok(
      allPage.sessions.some((row) => row.sessionId === registeredId),
      `registered session ${registeredId} missing from the all list`,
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
  for (const registeredId of seeded.preWalkIds) {
    assert.ok(
      afterReplace.sessions.some((row) => row.sessionId === registeredId),
      `pre-revocation session ${registeredId} missing after the enrollment was replaced`,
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
