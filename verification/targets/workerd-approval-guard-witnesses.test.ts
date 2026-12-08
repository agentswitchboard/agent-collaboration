// Workerd witnesses for approval guards the broader Workerd cases do not
// observe: each case arranges the one counterexample its guard decides, so
// removing that guard from the rebuilt test-support bundle turns it red.
import assert from "node:assert/strict";
import { test } from "node:test";
import { z } from "zod";
import {
  ApprovalWorkerdHost,
  commandPath,
  committedResult,
  dueSchema,
  holder,
  hourMs,
  initializeApprovals,
  invokeApprovalWitness,
  raiseRequest,
  typedResult,
  uuid,
} from "./workerd-approval-store-witness.ts";

test("Workerd fences another holder from a corrupt request it does not hold", async (): Promise<void> => {
  const central = await ApprovalWorkerdHost.start();
  const database = "approval-foreign-holder";
  try {
    // Arrange: the first holder's request, then another registered holder.
    await initializeApprovals(central, database);
    const request = raiseRequest(1, "Held by the first run");
    committedResult(
      await invokeApprovalWitness({
        central,
        database,
        command: { kind: "raise", holder, request },
      }),
    );
    const otherHolder = {
      ...holder,
      machine: uuid(5711),
      enrollment: uuid(5712),
      runId: uuid(5713),
    };
    committedResult(
      await invokeApprovalWitness({
        central,
        database,
        command: { kind: "storeEnrollment", holder: otherHolder, live: true },
      }),
    );
    committedResult(
      await invokeApprovalWitness({
        central,
        database,
        command: { kind: "register", holder: otherHolder },
      }),
    );
    committedResult(
      await invokeApprovalWitness({
        central,
        database,
        command: { kind: "corrupt", requestId: request.requestId, field: "requestKind" },
      }),
    );

    // Act: the other holder raises the same request identity.
    const foreign = await invokeApprovalWitness({
      central,
      database,
      command: {
        kind: "raise",
        holder: otherHolder,
        request: { ...request, holder: { routerRun: otherHolder.runId, sessionId: uuid(5714) } },
      },
    });

    // Assert: the row is never decoded for a holder that does not hold it.
    assert.equal(
      foreign.error,
      null,
      `a foreign holder decoded another holder's corrupt request: ${foreign.error}`,
    );
    assert.deepEqual(typedResult(foreign), { kind: "contentsDiffer" });
    assert.equal(foreign.writes, 0);
  } finally {
    await central.close();
  }
});

test("Workerd applies an approval alarm only once its clock reaches the deadline", async (): Promise<void> => {
  const central = await ApprovalWorkerdHost.start();
  const database = "approval-alarm-clock";
  try {
    // Arrange: one waiting request and its exact deadline subject.
    await initializeApprovals(central, database);
    const request = raiseRequest(1, "Waits for its deadline");
    committedResult(
      await invokeApprovalWitness({
        central,
        database,
        command: { kind: "raise", holder, request },
      }),
    );
    const [due] = dueSchema.parse(
      await central.dispatchJson(commandPath(database), {
        atMs: hourMs,
        command: { kind: "dueRows", cutoffMs: hourMs, limit: 10 },
      }),
    ).rows;
    assert.ok(due !== undefined);
    const deadline = { kind: "deadline", subject: due.subject, deadlineMs: hourMs };

    // Act: the exact deadline alarm, one millisecond early.
    const early = await invokeApprovalWitness({
      central,
      database,
      atMs: hourMs - 1,
      command: deadline,
    });

    // Assert: nothing ends early; at the deadline the request times out.
    assert.deepEqual(
      committedResult(early),
      [],
      "an alarm applied before its deadline timed the request out",
    );
    assert.equal(early.writes, 0, "an alarm applied before its deadline wrote");
    const onTime = await invokeApprovalWitness({
      central,
      database,
      atMs: hourMs,
      command: deadline,
    });
    assert.deepEqual(
      z
        .array(z.object({ requestId: z.string() }))
        .parse(committedResult(onTime))
        .map(({ requestId }) => requestId),
      [request.requestId],
    );
  } finally {
    await central.close();
  }
});

test("Workerd never retires a run again when its read reports it active", async (): Promise<void> => {
  const central = await ApprovalWorkerdHost.start();
  const database = "approval-retire-twice";
  try {
    // Arrange: the registered run is retired.
    await initializeApprovals(central, database);
    const retired = await invokeApprovalWitness({
      central,
      database,
      command: { kind: "retire", holder },
    });
    assert.deepEqual(committedResult(retired), { Ok: null });

    // Act: a replacement run registers while the last-run read reports the
    // retired run as active (the native `ReadCellFault`).
    const replacement = await invokeApprovalWitness({
      central,
      database,
      readFault: { query: "lastRun", column: "retired_at" },
      command: { kind: "register", holder: { ...holder, runId: uuid(5715) } },
    });

    // Assert: only the retire statement's own comparison refuses the stale plan.
    assert.equal(replacement.committed, false, "a retired run was retired again");
    assert.match(replacement.error ?? "", /GuardChanged/);
  } finally {
    await central.close();
  }
});
