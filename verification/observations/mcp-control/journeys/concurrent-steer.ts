// Steering an agent that takes a second prompt into its running turn (V10 cases 3 and 4). The
// running case is decided by concurrent-steer-oracle.ts. The idle case must be refused with its
// reason and next moves, and nothing may reach the agent in the steer's place.
import { z } from "zod";
import type { WireEntry } from "../../providers/acp/session-control-stdio-gate.ts";
import {
  decideConcurrentSteer,
  toolProgress,
  type ConcurrentSteer,
} from "../observations/concurrent-steer-oracle.ts";
import {
  foldObservationReads,
  type NumberedEvent,
  type ObservationRead,
} from "../observations/observation-ledger.ts";
import {
  sameSession,
  sessionRefSchema,
  type SessionRef,
} from "../observations/observation-models.ts";
import {
  baseline,
  closeSession,
  createSession,
  type CaseInputs,
  type CaseResult,
} from "./journey-cases.ts";
import { answered, nextCursor, observe, observeUntilTurnsEnd, record } from "./journey-steps.ts";
import {
  APPLIED,
  control,
  inspect,
  isAgentReply,
  negotiated,
  notOffered,
  observed,
  preparePrompt,
  promptFrame,
  requireAdmission,
  requireFailure,
  requireOperation,
  startPrompt,
  waitForWire,
  waitOperation,
  wireEntries,
} from "./session-control-steps.ts";

const RUNNING = "concurrentSteer";
const IDLE = "idleSteer";
/** Long enough to steer into, and short enough that agy keeps it in the foreground. */
const COMMAND = "sleep 8";
const ORIGINAL_LINES = 20;
export const IDLE_STEER_REASON = "no running turn";
export const IDLE_STEER_NEXT_MOVES = ["send a prompt", "use auto"] as const;

const steeredSchema = z.looseObject({
  output: z.looseObject({
    kind: z.literal("available"),
    settlement: z.looseObject({ kind: z.literal("steered"), target: sessionRefSchema }),
  }),
});

function eventsSince(
  target: SessionRef,
  reads: readonly ObservationRead[],
): readonly NumberedEvent[] {
  const ledger = foldObservationReads(target, reads);
  if (ledger.kind !== "continuous") throw new Error(`the observation is ${ledger.kind}`);
  if (ledger.tooLarge.length > 0) throw new Error("an oversized event hid observed output");
  return ledger.events;
}

/** Waits until the command is running; returns why not when the turn went another way. */
async function untilCommandRuns(
  inputs: CaseInputs,
  target: SessionRef,
  reads: ObservationRead[],
): Promise<string | null> {
  for (let attempt = 0; attempt < 60; attempt += 1) {
    const events = eventsSince(target, reads);
    if (events.some(({ event }) => event.kind === "interactionRequested"))
      return `the agent asked for an approval to run ${COMMAND}`;
    if (events.some(({ event }) => event.kind === "turnEnded"))
      return `the turn ended before ${COMMAND} was seen running`;
    if (toolProgress(events, COMMAND).at(-1)?.status === "inProgress") return null;
    reads.push(
      await observe(
        inputs.context,
        `steer-await-tool-${attempt}`,
        target,
        nextCursor(target, reads),
        1,
      ),
    );
  }
  return `the agent never ran ${COMMAND}`;
}

export async function concurrentSteerCase(inputs: CaseInputs): Promise<CaseResult> {
  await negotiated(inputs);
  const target = await createSession(inputs, "steer-create", control(inputs).savedMode);
  if ((await inspect(inputs, "steer-capability", target)).capabilities?.steer !== true)
    return notOffered(RUNNING, "the Router does not offer a steer on this endpoint");
  const reads = [await baseline(inputs, "steer-baseline", target)];

  const original = await preparePrompt(inputs, target, "steer-original");
  const message = await preparePrompt(inputs, target, "steer-message");
  const name = original.operationId.slice(-6).toUpperCase();
  const steer: ConcurrentSteer = {
    sessionId: target.sessionId,
    originalToken: original.token,
    steerToken: message.token,
    command: COMMAND,
    originalMarkers: Array.from(
      { length: ORIGINAL_LINES },
      (_, index) => `ORIGINAL-${name}-${String(index + 1).padStart(2, "0")}`,
    ),
    steerMarker: `STEERED-${name}`,
  };
  const originalText = `Run exactly the shell command ${COMMAND} once and wait for it to finish. Run nothing else. Then write ${ORIGINAL_LINES} lines, numbered ${steer.originalMarkers[0]} to ${steer.originalMarkers.at(-1)}, one per line, each followed by "is one line of the first answer". Write every line. [${original.token}]`;
  requireAdmission(
    await startPrompt(inputs, "steer-original", target, { ...original, text: originalText }),
    original.operationId,
    target,
  );
  const notRunning = await untilCommandRuns(inputs, target, reads);
  if (notRunning !== null)
    return { name: RUNNING, target, verdict: { kind: "inconclusive", reason: notRunning } };
  const messageText = `Keep going and finish everything already asked for. After the last of those lines, add one more line that says ${steer.steerMarker}. [${message.token}]`;
  requireAdmission(
    await startPrompt(inputs, "steer-message", target, { ...message, text: messageText }, "steer"),
    message.operationId,
    target,
  );
  const settled = steeredSchema.parse(
    answered(await waitOperation(inputs, "steer-message-wait", message.operationId), "the steer"),
  );
  if (!sameSession(settled.output.settlement.target, target))
    throw new Error("the steer settled on another Session");

  // Everything below reads. The agent's reply to the steer's own request ends the combined work.
  const request = await waitForWire(
    inputs,
    "the steer request",
    promptFrame(target, message.token),
  );
  answered(
    await waitOperation(inputs, "steer-original-wait", original.operationId),
    "the original",
  );
  await waitForWire(
    inputs,
    "the reply to the steer request",
    (entry) =>
      isAgentReply("session/prompt")(entry) &&
      entry.sessionId === target.sessionId &&
      entry.frame?.id === request.frame?.id,
  );
  await observeUntilTurnsEnd(inputs.context, "steer-observe", target, reads, 1);
  // One read past the first turn's end, so a second turn started for the steer would show.
  reads.push(await observe(inputs.context, "steer-after", target, nextCursor(target, reads), 2));
  const verdict = decideConcurrentSteer(steer, eventsSince(target, reads), wireEntries(inputs));
  record(inputs.context, { step: "steer-verdict", target, steer, verdict });
  if (verdict.kind !== "joined") return { name: RUNNING, target, verdict };
  for (const [step, operationId] of [
    ["steer-original", original.operationId],
    ["steer-message", message.operationId],
  ] as const)
    await requireOperation(inputs, step, target, operationId, "conversationPrompt", APPLIED);
  if (inputs.store.nonTerminalCount() !== 0)
    throw new Error("the private store still holds an unfinished operation");
  return observed(
    RUNNING,
    target,
    `one turn finished ${COMMAND}, all ${ORIGINAL_LINES} original lines and then the steer`,
  );
}

/** Every frame the Router sent this Session between two points in the capture. */
export function framesToAgent(
  wire: readonly WireEntry[],
  sessionId: string,
  after: number,
  before: number,
): (string | null)[] {
  return wire
    .filter(
      (entry) =>
        entry.direction === "hostToAgent" &&
        entry.sessionId === sessionId &&
        entry.sequence > after &&
        entry.sequence < before,
    )
    .map((entry) => entry.method);
}

export async function idleSteerCase(inputs: CaseInputs): Promise<CaseResult> {
  if (!(await negotiated(inputs)).close) return notOffered(IDLE, "session/close");
  const target = await createSession(inputs, "idle-steer-create", control(inputs).savedMode);
  const steer = await preparePrompt(inputs, target, "idle-steer");
  if ((await inspect(inputs, "idle-steer-before", target)).state !== "idle")
    throw new Error("the new Session is not idle");
  const mark = wireEntries(inputs).at(-1)?.sequence;
  if (mark === undefined) throw new Error("the ACP capture is empty");

  const answer = await startPrompt(inputs, "idle-steer", target, steer, "steer");
  const outcome =
    answer.kind === "answered"
      ? await waitOperation(inputs, "idle-steer-wait", steer.operationId)
      : answer;
  const { effect } = requireFailure(
    outcome,
    steer.operationId,
    target,
    "noActiveTurn",
    IDLE_STEER_REASON,
  );
  for (const move of IDLE_STEER_NEXT_MOVES)
    requireFailure(outcome, steer.operationId, target, "noActiveTurn", move);
  if (effect !== "none") throw new Error(`the refused steer reports effect ${effect}`);
  if ((await inspect(inputs, "idle-steer-after", target)).state !== "idle")
    throw new Error("the refused steer left the Session busy");

  // The close travels the same pipe after the steer, so a steer sent late would come before it.
  await closeSession(inputs, target, "idle-steer-close");
  const wire = wireEntries(inputs);
  const close = wire.find(
    (entry) =>
      entry.direction === "hostToAgent" &&
      entry.method === "session/close" &&
      entry.sessionId === target.sessionId,
  );
  if (close === undefined) throw new Error("the close never reached the agent");
  const sent = framesToAgent(wire, target.sessionId, mark, close.sequence);
  record(inputs.context, { step: "idle-steer-frames", target, mark, close: close.sequence, sent });
  if (sent.length > 0 || wire.some(promptFrame(target, steer.token)))
    return {
      name: IDLE,
      target,
      verdict: { kind: "failed", reason: `the refused steer sent ${sent.join(", ")}` },
    };
  return observed(
    IDLE,
    target,
    "refused with its reason and next moves; nothing reached the agent",
  );
}
