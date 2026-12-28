// Exercises the central session service's register, creator, workspace,
// rollback and row-ceiling rules in a SQLite Durable Object, reopening it after
// each applying request. Endings and ended-since pages are in
// workerd-session-endings.test.ts.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import {
  authenticateCommand,
  bindSessionCentral,
  command,
  creator,
  crashRecovery,
  endCause,
  endCommand,
  endedAt,
  enrollmentId,
  fixtureSecret,
  fixtureTime,
  fixtureWorkspace,
  machineId,
  measuredRows,
  presentedSecret,
  refusedStoreCommand,
  register,
  registerCommand,
  registeredSchema,
  sessionId,
  type JsonValue,
  type SessionResponse,
} from "./workerd-session-cases.ts";
import { WorkerdStorage, centralTestBundle } from "./workerd-storage.ts";

let central: WorkerdStorage;

before(async () => {
  central = await WorkerdStorage.start(centralTestBundle());
  bindSessionCentral(central);
});

after(async () => {
  await central?.close();
});

test("Workerd registers an address once, rotates only an unused secret, and ends it once", async () => {
  const object = "session-register";
  const address = { machineId, sessionId: "agent-a" };
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  assert.deepEqual(
    (await command(object, endCommand({ kind: "address", agentSessionId: "never-seen" }))).reply,
    { result: "noSuchSession" },
  );

  const first = await register(object, registerCommand("agent-a", 100, 1));
  assert.deepEqual(first, {
    result: "registered",
    centralSessionId: sessionId(100),
    address,
    secret: fixtureSecret(1),
  });
  assert.deepEqual((await command(object, registerCommand("agent-a", 101, 2))).reply, {
    result: "alreadyRegistered",
  });

  const recovery = registerCommand("agent-a", 102, 3, { mode: crashRecovery });
  assert.deepEqual(await register(object, recovery, { now: fixtureTime + 1 }), {
    result: "registered",
    centralSessionId: sessionId(100),
    address,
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
    result: "noSuchSession",
  });
  assert.deepEqual((await authenticate(fixtureSecret(3))).reply, { admitted: true });
  const byId = endCommand({
    kind: "centralId",
    sessionId: first.centralSessionId,
    attachmentGeneration: 1,
  });
  assert.deepEqual((await command(object, byId, { now: fixtureTime + 2 })).reply, {
    result: "settled",
    ...settled,
    address,
  });
  assert.deepEqual((await command(object, byId, { now: fixtureTime + 9 })).reply, {
    result: "alreadySettled",
    ...settled,
    address,
  });
  assert.deepEqual((await command(object, registerCommand("agent-a", 104, 5))).reply, {
    result: "addressEnded",
  });
  assert.deepEqual((await authenticate(fixtureSecret(3))).reply, { admitted: false });
  const since = { kind: "endedSince", request: { since: endedAt(0) } };
  assert.deepEqual((await command(object, since)).reply, {
    sessions: [{ agentSessionId: "agent-a", ...settled }],
    next: null,
  });
});

const refusal = (kind: string): JsonValue => ({ result: "refused", reason: { kind } });

test("D136 allows ordinary peers only in the creator's workspace and denies ordinary starts by delegates", async () => {
  const object = "session-parent-constraint";
  await command(object, { kind: "seed", unrelatedSessions: 0 });
  const parent = await register(object, registerCommand("parent", 100, 1));
  const parentCreator = creator(parent.centralSessionId, presentedSecret(parent.secret));
  const child = { kind: "delegate", parent: parent.centralSessionId };
  const otherWorkspace = sessionId(0x8f1);

  const sibling = await register(
    object,
    registerCommand("sibling", 101, 2, { creator: parentCreator, workspaceId: fixtureWorkspace }),
  );
  assert.deepEqual(
    (await command(object, { kind: "facts", sessionId: sibling.centralSessionId })).reply,
    { state: "live" },
  );

  const foreignOrdinary = registerCommand("foreign-ordinary", 102, 3, {
    creator: parentCreator,
    workspaceId: otherWorkspace,
  });
  const foreignDelegate = registerCommand("foreign-delegate", 103, 4, {
    creator: parentCreator,
    sessionKind: child,
    workspaceId: otherWorkspace,
  });
  for (const request of [foreignOrdinary, foreignDelegate]) {
    assert.deepEqual(
      (await command(object, request)).reply,
      refusal("crossWorkspaceDelegateDenied"),
    );
  }

  const delegate = await register(
    object,
    registerCommand("delegate", 104, 5, { creator: parentCreator, sessionKind: child }),
  );
  const delegateCreator = creator(delegate.centralSessionId, presentedSecret(delegate.secret));
  for (const [index, workspaceId] of [fixtureWorkspace, otherWorkspace].entries()) {
    const request = registerCommand(`delegate-ordinary-${index}`, 105 + index, 6 + index, {
      creator: delegateCreator,
      workspaceId,
    });
    assert.deepEqual((await command(object, request)).reply, refusal("creatorNotAllowed"));
  }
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
        registerCommand("ordinary-from-delegate", 102, 3, {
          creator: creator(delegate.centralSessionId, presentedSecret(delegate.secret)),
        }),
      )
    ).reply,
    { result: "refused", reason: { kind: "creatorNotAllowed" } },
  );
  await checkDelegateDepth(object, delegate);
  await command(
    object,
    endCommand({
      kind: "centralId",
      sessionId: parent.centralSessionId,
      attachmentGeneration: 1,
    }),
  );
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

const measuredBudgetsBySize = new Map<number, readonly number[]>();

for (const size of [20, 10_000]) {
  test(`Workerd row ceilings with ${size} actor sessions`, async (context) => {
    const object = `session-budget-${size}`;
    await command(object, { kind: "seed", unrelatedSessions: size - 3 });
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
    const { nestedReads, registrationReads } = await measureNestedRegistration(object, second);
    context.diagnostic(`nested facts/register = ${nestedReads}/${registrationReads}`);
    const live = await command(object, { kind: "facts", sessionId: first.centralSessionId });
    assert.deepEqual(live.reply, { state: "live" });
    await command(
      object,
      endCommand({
        kind: "centralId",
        sessionId: first.centralSessionId,
        attachmentGeneration: 1,
      }),
    );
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
    const endedDelegateReads = measuredRows(endedDelegate);
    assert.ok(endedDelegateReads <= 3, JSON.stringify(endedDelegate.reads));
    context.diagnostic("ended-enrollment delegate admission = " + endedDelegateReads);

    const admission = [measuredRows(live), measuredRows(ended), measuredRows(missing)] as const;
    const vector = [
      addressFound,
      addressMiss,
      admission[0],
      admission[1],
      admission[2],
      delegateReads,
      nestedReads,
      registrationReads,
      endedDelegateReads,
    ] as const;
    measuredBudgetsBySize.set(size, vector);
    context.diagnostic(
      `address found/missing = ${addressFound}/${addressMiss}; admission live/ended/missing = ${admission.join("/")}`,
    );
    context.diagnostic(`live delegate admission = ${delegateReads}`);
    // A live delegate also reads its parent's and its own workspace allowance (R48).
    assert.ok(delegateReads <= 7, JSON.stringify(liveDelegate.reads));
    // session_by_claimed_address.sql seeks the unique claim index (1 row) and joins
    // actor_machine_sessions by PK (1 row) on a hit; misses read <= 1 row.
    assert.ok(addressFound <= 2 && addressMiss <= 1, JSON.stringify({ addressFound, addressMiss }));
    assert.ok(
      admission[0] <= 5 && admission[1] <= 3 && admission[2] <= 1,
      JSON.stringify({ live: live.reads, ended: ended.reads, missing: missing.reads }),
    );
    if (size === 10_000) {
      const baseline = measuredBudgetsBySize.get(20);
      if (baseline !== undefined) {
        assert.deepEqual(
          vector,
          baseline,
          "row reads grew between 20 and 10,000 sessions (address found/missing, live/ended/missing, delegate live/ended-enrollment)",
        );
      }
    }
  });
}

async function checkDelegateDepth(
  object: string,
  delegate: Awaited<ReturnType<typeof register>>,
): Promise<void> {
  const grandchild = await register(
    object,
    registerCommand("grandchild", 102, 3, {
      creator: creator(delegate.centralSessionId, presentedSecret(delegate.secret)),
      sessionKind: { kind: "delegate", parent: delegate.centralSessionId },
    }),
  );
  const directParent = { machineId, enrollmentId, sessionId: delegate.centralSessionId };
  assert.deepEqual(
    (
      await command(object, {
        kind: "approvalFacts",
        requestedOrganization: sessionId(700),
        sessionId: grandchild.centralSessionId,
      })
    ).reply,
    { live: true, route: { kind: "delegate", parent: directParent } },
  );
  assert.deepEqual(
    (
      await command(
        object,
        registerCommand("too-deep", 103, 4, {
          creator: creator(grandchild.centralSessionId, presentedSecret(grandchild.secret)),
          sessionKind: { kind: "delegate", parent: grandchild.centralSessionId },
        }),
      )
    ).reply,
    refusal("creatorNotAllowed"),
  );
}

async function measureNestedRegistration(
  object: string,
  second: Awaited<ReturnType<typeof register>>,
) {
  const nested = await command(
    object,
    registerCommand("budget-grandchild", 102, 3, {
      creator: creator(second.centralSessionId, presentedSecret(second.secret)),
      sessionKind: { kind: "delegate", parent: second.centralSessionId },
    }),
  );
  const third = registeredSchema.parse(nested.reply);
  const nestedFacts = await command(object, { kind: "facts", sessionId: third.centralSessionId });
  assert.deepEqual(nestedFacts.reply, {
    state: "live",
    parent: { sessionId: second.centralSessionId, machineId, enrollmentId },
  });
  const nestedReads = measuredRows(nestedFacts);
  const registrationReads = measuredRows(nested);
  assert.ok(nestedReads <= 7, JSON.stringify(nestedFacts.reads));
  assert.ok(registrationReads > 0 && registrationReads <= 32, JSON.stringify(nested.reads));
  return { nestedReads, registrationReads };
}
