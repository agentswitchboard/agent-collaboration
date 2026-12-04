import assert from "node:assert/strict";
import {
  type ApprovalWorkerdHost,
  assertRollbackAtEachWrite,
  commandPath,
  committedResult,
  dueSchema,
  holder,
  hourMs,
  invokeApprovalWitness,
  raiseRequest,
  type stopRequest,
  typedResult,
  unrelatedSession,
  uuid,
} from "./workerd-approval-store-witness.ts";

export async function verifyRunReplacement(
  central: ApprovalWorkerdHost,
  database: string,
  priorStop: ReturnType<typeof stopRequest>,
): Promise<void> {
  const replacement = { ...holder, runId: uuid(5503) };
  await assertRollbackAtEachWrite({
    central,
    database,
    writes: 6,
    command: { kind: "register", holder: replacement },
  });
  const retired = await invokeApprovalWitness({
    central,
    database,
    command: { kind: "stop", holder, request: priorStop },
  });
  assert.deepEqual(typedResult(retired), {
    kind: "authorityRefused",
    refusal: { kind: "runRetired" },
  });
  assert.equal(retired.writes, 0);

  const last = {
    ...raiseRequest(5, "Enrollment", unrelatedSession.sessionId),
    holder: { routerRun: replacement.runId, sessionId: unrelatedSession.sessionId },
  } satisfies ReturnType<typeof raiseRequest>;
  assert.equal(
    (
      await invokeApprovalWitness({
        central,
        database,
        command: { kind: "raise", holder: replacement, request: last },
      })
    ).writes,
    4,
  );
  committedResult(
    await invokeApprovalWitness({
      central,
      database,
      command: { kind: "storeEnrollment", holder: replacement, live: false },
    }),
  );
  await assertRollbackAtEachWrite({
    central,
    database,
    writes: 7,
    command: { kind: "endEnrollment", holder: replacement },
  });
  const due = dueSchema.parse(
    await central.dispatchJson(commandPath(database), {
      atMs: hourMs,
      command: { kind: "dueRows", cutoffMs: hourMs, limit: 10 },
    }),
  );
  assert.equal(due.rows.length, 1);
  assert.equal(due.rows[0]?.subject, `ended-enrollment:${replacement.runId}`);
}
