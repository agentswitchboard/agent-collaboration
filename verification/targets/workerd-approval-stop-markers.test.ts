import assert from "node:assert/strict";
import { test } from "node:test";
import { z } from "zod";
import {
  ApprovalWorkerdHost,
  committedResult,
  holder,
  initializeApprovals,
  invokeApprovalWitness,
  raiseRequest,
  snapshot,
  stopRequest,
  typedResult,
} from "./workerd-approval-store-witness.ts";

test("Workerd reopens a provider local-refusal marker and rejects invalid stored pairs", async (): Promise<void> => {
  const central = await ApprovalWorkerdHost.start();
  const database = "approval-stop-marker-families";
  const providerRaise = raiseRequest(1, "Provider request");
  // Every stored stop marker is a provider marker (`initiative/D120`): an unknown cause and
  // the retired held-call family are both corrupt.
  const corruptions = [
    { corrupt: "unknownStopCause", column: /Corrupt.*approval_requests\.stop_cause/ },
    { corrupt: "retiredStopFamily", column: /Corrupt.*approval_requests\.stop_family/ },
  ] as const;
  const standing = {
    kind: "stands",
    ending: { kind: "cancelled", reason: { kind: "stopped", cause: "holderRefusedLocally" } },
  };
  const request = { ...stopRequest(providerRaise), cause: "holderRefusedLocally" };
  try {
    await initializeApprovals(central, database);
    const stopped = await invokeApprovalWitness({
      central,
      database,
      command: { kind: "stop", holder, request },
    });
    assert.deepEqual(typedResult(stopped), standing);
    assert.equal(stopped.writes, 1);

    await central.reopen();
    const storedRows = (await snapshot(central, database))
      .map((row) => z.array(z.unknown()).parse(JSON.parse(row)))
      .filter((row) => row[0] === "request");
    const marker = storedRows.find((row) => row[2] === providerRaise.requestId);
    assert.deepEqual(marker?.slice(-3, -1), ["provider", "holder_refused_locally"]);

    const replay = await invokeApprovalWitness({
      central,
      database,
      command: { kind: "raise", holder, request: providerRaise },
    });
    assert.deepEqual(typedResult(replay), { kind: "alreadyStopped" });
    assert.equal(replay.writes, 0);

    for (const { corrupt, column } of corruptions) {
      await initializeFreshMarker(central, `${database}-${corrupt}`, request);
      committedResult(
        await invokeApprovalWitness({
          central,
          database: `${database}-${corrupt}`,
          command: { kind: "corrupt", requestId: request.requestId, field: corrupt },
        }),
      );
      const rejected = await invokeApprovalWitness({
        central,
        database: `${database}-${corrupt}`,
        command: { kind: "stop", holder, request },
      });
      assert.match(rejected.error ?? "", column);
      assert.equal(rejected.committed, false);
      assert.equal(rejected.writes, 0);
    }
  } finally {
    await central.close();
  }
});

async function initializeFreshMarker(
  central: ApprovalWorkerdHost,
  database: string,
  request: Record<string, unknown>,
): Promise<void> {
  await initializeApprovals(central, database);
  committedResult(
    await invokeApprovalWitness({
      central,
      database,
      command: { kind: "stop", holder, request },
    }),
  );
}
