// Exercises the central session service in a SQLite Durable Object and reopens it
// after each applying request. The driver supplies clock, IDs and secrets.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { z } from "zod";
import { WorkerdStorage, centralTestBundle } from "./workerd-storage.ts";

const fixtureTime = Date.parse("2026-11-22T10:00:00.000Z");
const idleEndTime = "2026-11-22T10:10:00.000Z";
const sessionId = (number: number): string =>
  `019ac1c0-0000-7000-8000-${number.toString(16).padStart(12, "0")}`;
const fixtureSecret = (seed: number): string => Buffer.alloc(32, seed).toString("base64url");
const machineId = sessionId(1);
const enrollmentId = sessionId(2);
const fixtureWorkspace = sessionId(0x8f0);
const ordinary = { kind: "ordinary" };
const operator = { kind: "routerOperator" };
const initial = { kind: "initial" };
const crashRecovery = { kind: "crashRecovery" };
const endCause = { kind: "endedForGood" };

const jsonSchema = z.json();
type JsonValue = z.infer<typeof jsonSchema>;

const responseSchema = z.strictObject({
  reply: jsonSchema,
  reads: z.array(
    z.strictObject({ statement: z.enum(["address", "other"]), rowsRead: z.int().nonnegative() }),
  ),
});
const registeredSchema = z.strictObject({
  result: z.literal("registered"),
  centralSessionId: z.uuidv7(),
  secret: z.string(),
});

type SessionResponse = z.infer<typeof responseSchema>;
type Registered = z.infer<typeof registeredSchema>;

interface RegisterOptions {
  readonly creator?: JsonValue;
  readonly sessionKind?: JsonValue;
  readonly workspaceId?: string | null;
  readonly mode?: JsonValue;
}

function registerCommand(
  agentSessionId: string,
  candidate: number,
  secretSeed: number,
  options: RegisterOptions = {},
): JsonValue {
  const sessionKind = options.sessionKind ?? ordinary;
  const defaultWorkspace = isDelegate(sessionKind) ? null : fixtureWorkspace;
  return {
    kind: "register",
    request: {
      agentSessionId,
      workspaceId: options.workspaceId === undefined ? defaultWorkspace : options.workspaceId,
      creator: options.creator ?? operator,
      agentProgram: "codex",
      sessionKind,
      mode: options.mode ?? initial,
    },
    candidateId: sessionId(candidate),
    secretSeed,
  };
}

function isDelegate(kind: JsonValue): boolean {
  return z.object({ kind: z.string() }).parse(kind).kind === "delegate";
}

function endCommand(target: JsonValue): JsonValue {
  return { kind: "end", request: { target, cause: endCause } };
}

function authenticateCommand(session: string, secret: string): JsonValue {
  return { kind: "authenticate", sessionId: session, presented: presentedSecret(secret) };
}

function creator(session: string, presented: JsonValue): JsonValue {
  return { kind: "session", sessionId: session, presented };
}

function presentedSecret(secret: string): JsonValue {
  return { kind: "secret", secret };
}

function endedAt(offsetMs: number): string {
  return new Date(fixtureTime + offsetMs).toISOString();
}

let central: WorkerdStorage;

before(async () => {
  central = await WorkerdStorage.start(centralTestBundle());
});

after(async () => {
  await central?.close();
});

interface CaseOptions {
  readonly now?: number;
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
  const scopedObject = [options.organization ?? sessionId(700), object].join(".");
  const response = await fetchCase(scopedObject, "sessions", {
    machineId,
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

async function register(
  object: string,
  input: JsonValue,
  options: CaseOptions = {},
): Promise<Registered> {
  return registeredSchema.parse((await command(object, input, options)).reply);
}

async function refusedStoreCommand(
  object: string,
  input: JsonValue,
  failurePattern: RegExp,
  options: Pick<CaseOptions, "now" | "enrollment" | "organization"> = {},
): Promise<void> {
  const scopedObject = [options.organization ?? sessionId(700), object].join(".");
  const response = await fetchCase(scopedObject, "sessions", {
    machineId,
    enrollmentId: options.enrollment ?? enrollmentId,
    nowMs: options.now ?? fixtureTime,
    command: input,
  });
  assert.equal(response.status, 409, await response.clone().text());
  const { failure } = z.strictObject({ failure: z.string() }).parse(await response.json());
  assert.match(failure, failurePattern);
  const crash = await fetchCase(scopedObject, "crash", null);
  assert.equal(crash.ok, false);
  await crash.text();
}

test("Workerd registers an address once, rotates only an unused secret, and ends it once", async () => {
  const object = "session-register";
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  assert.deepEqual(
    (await command(object, endCommand({ kind: "address", agentSessionId: "never-seen" }))).reply,
    { result: "noSuchSession" },
  );

  const first = await register(object, registerCommand("agent-a", 100, 1));
  assert.deepEqual(first, {
    result: "registered",
    centralSessionId: sessionId(100),
    secret: fixtureSecret(1),
  });
  assert.deepEqual((await command(object, registerCommand("agent-a", 101, 2))).reply, {
    result: "alreadyRegistered",
  });

  const recovery = registerCommand("agent-a", 102, 3, { mode: crashRecovery });
  assert.deepEqual(await register(object, recovery, { now: fixtureTime + 1 }), {
    result: "registered",
    centralSessionId: sessionId(100),
    secret: fixtureSecret(3),
  });
  const authenticate = (secret: string): Promise<SessionResponse> =>
    command(object, authenticateCommand(first.centralSessionId, secret));
  assert.deepEqual((await authenticate(fixtureSecret(1))).reply, { admitted: false });
  assert.deepEqual((await authenticate(fixtureSecret(3))).reply, { admitted: true });
  assert.deepEqual(
    (await command(object, registerCommand("agent-a", 103, 4, { mode: crashRecovery }))).reply,
    { result: "alreadyRegistered" },
  );
  assert.deepEqual((await authenticate(fixtureSecret(3))).reply, { admitted: true });

  const settled = {
    centralSessionId: first.centralSessionId,
    settlement: { state: "ended", cause: endCause, time: endedAt(2) },
  };
  const byAddress = endCommand({ kind: "address", agentSessionId: "agent-a" });
  assert.deepEqual((await command(object, byAddress, { now: fixtureTime + 2 })).reply, {
    result: "settled",
    ...settled,
  });
  const byId = endCommand({ kind: "centralId", sessionId: first.centralSessionId });
  assert.deepEqual((await command(object, byId, { now: fixtureTime + 9 })).reply, {
    result: "alreadySettled",
    ...settled,
  });
  assert.deepEqual((await command(object, registerCommand("agent-a", 104, 5))).reply, {
    result: "alreadyRegistered",
  });
  assert.deepEqual((await authenticate(fixtureSecret(3))).reply, { admitted: false });
  const since = { kind: "endedSince", request: { since: endedAt(0) } };
  assert.deepEqual((await command(object, since)).reply, {
    sessions: [{ agentSessionId: "agent-a", ...settled }],
    next: null,
  });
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
    const target = { kind: "centralId", sessionId: session.centralSessionId };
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

test("Workerd orders creator authentication first and keeps a delegate in its parent's workspace", async () => {
  const object = "session-creator";
  await command(object, { kind: "seed", unrelatedSessions: 0 });

  const parent = await register(object, registerCommand("parent", 100, 1));
  const parentCreator = creator(parent.centralSessionId, presentedSecret(parent.secret));
  const child = { kind: "delegate", parent: parent.centralSessionId };
  const mismatched = { kind: "delegate", parent: sessionId(888) };
  assert.deepEqual(
    (
      await command(
        object,
        registerCommand("child", 101, 2, { creator: parentCreator, sessionKind: mismatched }),
      )
    ).reply,
    { result: "refused", reason: { kind: "parentNotValid" } },
  );
  const childRequest = registerCommand("child", 101, 2, {
    creator: parentCreator,
    sessionKind: child,
  });
  const delegate = await register(object, childRequest);
  const parentFacts = { sessionId: parent.centralSessionId, machineId, enrollmentId };
  assert.deepEqual(
    (await command(object, { kind: "facts", sessionId: delegate.centralSessionId })).reply,
    { state: "live", parent: parentFacts },
  );

  const routeRequest = {
    kind: "approvalFacts",
    sessionId: delegate.centralSessionId,
    requestedOrganization: sessionId(700),
  };
  const delegateRoute = { live: true, route: { kind: "delegate", parent: parentFacts } };
  assert.deepEqual((await command(object, routeRequest)).reply, delegateRoute);
  assert.deepEqual(
    await command(object, { ...routeRequest, requestedOrganization: sessionId(701) }),
    { reply: { live: false, route: null }, reads: [] },
  );
  const foreignOrganization = sessionId(701);
  await command(
    object,
    { kind: "seed", unrelatedSessions: 0 },
    { organization: foreignOrganization },
  );
  assert.deepEqual(await command(object, routeRequest, { organization: foreignOrganization }), {
    reply: { live: false, route: null },
    reads: [],
  });

  const withCreator = (presented: JsonValue): JsonValue =>
    registerCommand("child-2", 102, 3, {
      creator: creator(parent.centralSessionId, presented),
      sessionKind: child,
    });
  assert.deepEqual((await command(object, withCreator({ kind: "nothing" }))).reply, {
    result: "noSecret",
  });
  assert.deepEqual(
    (await command(object, withCreator(presentedSecret(fixtureSecret(255))))).reply,
    { result: "wrongSecret" },
  );
  assert.deepEqual(
    (
      await command(
        object,
        registerCommand("grandchild", 102, 3, {
          creator: creator(delegate.centralSessionId, presentedSecret(delegate.secret)),
        }),
      )
    ).reply,
    { result: "refused", reason: { kind: "creatorNotAllowed" } },
  );
  await command(object, endCommand({ kind: "centralId", sessionId: parent.centralSessionId }));
  assert.deepEqual(
    (await command(object, { ...routeRequest, sessionId: parent.centralSessionId })).reply,
    { live: false, route: null },
  );
  assert.deepEqual((await command(object, routeRequest)).reply, delegateRoute);
  assert.deepEqual((await command(object, withCreator(presentedSecret(parent.secret)))).reply, {
    result: "sessionEnded",
  });
  assert.deepEqual(
    (await command(object, registerCommand("other", 103, 4), { enrollment: sessionId(999) })).reply,
    { result: "revoked" },
  );
  await command(object, { kind: "corruptState", sessionId: parent.centralSessionId });
  await refusedStoreCommand(object, routeRequest, /session_state/);
});

test("Workerd checks the machine's workspace allowance on register and on every authentication", async () => {
  const object = "session-workspace";
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  const refusal = (kind: string): JsonValue => ({ result: "refused", reason: { kind } });
  assert.deepEqual(
    (await command(object, registerCommand("none", 100, 1, { workspaceId: null }))).reply,
    refusal("workspaceRequired"),
  );
  assert.deepEqual(
    (await command(object, registerCommand("unknown", 100, 1, { workspaceId: sessionId(0x8f1) })))
      .reply,
    refusal("workspaceNotFound"),
  );
  const live = await register(object, registerCommand("live", 100, 1));
  assert.deepEqual(
    (await command(object, authenticateCommand(live.centralSessionId, live.secret))).reply,
    { admitted: true },
  );

  await command(object, { kind: "withdrawWorkspace" });
  assert.deepEqual(
    (await command(object, authenticateCommand(live.centralSessionId, live.secret))).reply,
    { admitted: false },
  );
  assert.deepEqual(
    (await command(object, registerCommand("after-withdrawal", 101, 2))).reply,
    refusal("workspaceNotAllowed"),
  );
  assert.deepEqual(
    (await command(object, { kind: "countActor", sessionId: sessionId(101) }, { reopen: false }))
      .reply,
    { count: 0 },
  );
});

test("Workerd rolls back a register that fails at each insert boundary", async () => {
  const object = "session-rollback";
  await command(object, { kind: "seed", unrelatedSessions: 0 });

  await command(object, { kind: "failSessionInsert" });
  await refusedStoreCommand(
    object,
    registerCommand("parent", 100, 1),
    /^the store is unavailable$/,
  );
  assert.deepEqual(
    (await command(object, { kind: "countActor", sessionId: sessionId(100) })).reply,
    {
      count: 0,
    },
  );

  await command(object, { kind: "clearFailures" });
  const parent = await register(object, registerCommand("parent", 100, 1));
  const childRequest = registerCommand("child", 101, 2, {
    creator: creator(parent.centralSessionId, presentedSecret(parent.secret)),
    sessionKind: { kind: "delegate", parent: parent.centralSessionId },
  });
  await command(object, { kind: "failDelegateInsert" });
  await refusedStoreCommand(object, childRequest, /^the store is unavailable$/);
  assert.deepEqual(
    (await command(object, { kind: "countActor", sessionId: sessionId(101) })).reply,
    {
      count: 0,
    },
  );
  await command(object, { kind: "clearFailures" });
  await register(object, childRequest);
});

test("Workerd fails a typed read when a stored session state is unknown", async () => {
  const object = "session-corrupt-state";
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  const registered = await register(object, registerCommand("agent", 100, 1));
  await command(object, { kind: "corruptState", sessionId: registered.centralSessionId });
  await refusedStoreCommand(
    object,
    { kind: "facts", sessionId: registered.centralSessionId },
    /session_state/,
  );
});

test("Workerd settles a session of an idle-ended enrollment at the stored time and can retry", async () => {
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
  const end = endCommand({ kind: "centralId", sessionId: registered.centralSessionId });
  assert.deepEqual((await command(object, end)).reply, { result: "revoked" });
  await command(object, { kind: "failSessionUpdate" });
  await refusedStoreCommand(object, end, /^the store is unavailable$/, {
    enrollment: replacementId,
    now: fixtureTime + 600_001,
  });
  await command(object, { kind: "clearFailures" });

  const afterClockRollback = { enrollment: replacementId, now: fixtureTime + 599_999 };
  const machineRevoked = {
    centralSessionId: registered.centralSessionId,
    settlement: { state: "ended", cause: { kind: "machineRevoked" }, time: idleEndTime },
  };
  assert.deepEqual((await command(object, end, afterClockRollback)).reply, {
    result: "alreadySettled",
    ...machineRevoked,
  });
  assert.deepEqual(
    (await command(object, registerCommand("idle", 101, 2), afterClockRollback)).reply,
    { result: "alreadyRegistered" },
  );
  const since = { kind: "endedSince", request: { since: endedAt(0) } };
  assert.deepEqual((await command(object, since, afterClockRollback)).reply, {
    sessions: [{ agentSessionId: "idle", ...machineRevoked }],
    next: null,
  });
});

function measuredRows(response: SessionResponse, addressOnly = false): number {
  const observations = addressOnly
    ? response.reads.filter(({ statement }) => statement === "address")
    : response.reads;
  assert.ok(observations.length > 0);
  return observations.reduce((total, observation) => total + observation.rowsRead, 0);
}

for (const size of [20, 10_000]) {
  test(`Workerd row ceilings with ${size} actor sessions`, async (context) => {
    const object = `session-budget-${size}`;
    await command(object, { kind: "seed", unrelatedSessions: size - 2 });
    const firstRegister = await command(object, registerCommand("budget-first", 100, 1));
    const first = registeredSchema.parse(firstRegister.reply);
    const addressMiss = measuredRows(firstRegister, true);
    const addressFound = measuredRows(
      await command(object, registerCommand("budget-first", 101, 2)),
      true,
    );
    const second = await register(
      object,
      registerCommand("budget-delegate", 101, 2, {
        creator: creator(first.centralSessionId, presentedSecret(first.secret)),
        sessionKind: { kind: "delegate", parent: first.centralSessionId },
      }),
    );
    const liveDelegate = await command(object, {
      kind: "facts",
      sessionId: second.centralSessionId,
    });
    assert.deepEqual(liveDelegate.reply, {
      state: "live",
      parent: { sessionId: first.centralSessionId, machineId, enrollmentId },
    });
    const delegateReads = measuredRows(liveDelegate);
    const live = await command(object, { kind: "facts", sessionId: first.centralSessionId });
    assert.deepEqual(live.reply, { state: "live" });
    await command(object, endCommand({ kind: "centralId", sessionId: first.centralSessionId }));
    const ended = await command(object, { kind: "facts", sessionId: first.centralSessionId });
    const missing = await command(object, { kind: "facts", sessionId: sessionId(999) });
    assert.deepEqual(ended.reply, { state: "unavailable" });
    assert.deepEqual(missing.reply, { state: "unavailable" });

    await command(
      object,
      { kind: "replaceIdleEnrollment", replacementId: sessionId(90) },
      { now: fixtureTime + 2 },
    );
    const endedDelegate = await command(object, {
      kind: "facts",
      sessionId: second.centralSessionId,
    });
    assert.deepEqual(endedDelegate.reply, { state: "unavailable" });
    assert.ok(measuredRows(endedDelegate) <= 3, JSON.stringify(endedDelegate.reads));
    context.diagnostic("ended-enrollment delegate admission = " + measuredRows(endedDelegate));

    const admission = [measuredRows(live), measuredRows(ended), measuredRows(missing)] as const;
    context.diagnostic(
      `address found/missing = ${addressFound}/${addressMiss}; admission live/ended/missing = ${admission.join("/")}`,
    );
    context.diagnostic(`live delegate admission = ${delegateReads}`);
    // A live delegate also reads its parent's and its own workspace allowance (R48).
    assert.ok(delegateReads <= 7, JSON.stringify(liveDelegate.reads));
    assert.ok(addressFound <= 1 && addressMiss <= 1);
    assert.ok(
      admission[0] <= 5 && admission[1] <= 3 && admission[2] <= 1,
      JSON.stringify({ live: live.reads, ended: ended.reads, missing: missing.reads }),
    );
  });
}
