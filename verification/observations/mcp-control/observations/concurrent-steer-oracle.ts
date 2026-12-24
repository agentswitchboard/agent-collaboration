// Decides whether a steer joined a running turn on an agent that steers by a second
// `session/prompt` (D83, D87, V10 case 3). The recorded agy session shows why a confirmed steer
// is not enough: the first request answers `end_turn` 2 ms after the steer while its tool is
// still running, so a Router that believed that reply would end the turn, and the caller would
// lose the answer. What counts is the content of one turn: the tool finished, the whole original
// answer, and only then what the steer asked for.
//
// Known limit (Lead ruling on F14): if the agent had already finished and its reply was still in
// flight, it runs the steer as a new prompt and nothing on the wire says so. The order check
// below, steer accepted before the tool completed, keeps this journey clear of that window.
import { z } from "zod";
import type { WireEntry } from "../../providers/acp/session-control-stdio-gate.ts";
import type { NumberedEvent } from "./observation-ledger.ts";
import { agentReplyText, reconstructTurns } from "./observation-turns.ts";

export interface ConcurrentSteer {
  readonly sessionId: string;
  /** Marks the original prompt and, separately, the steer in the frames sent to the agent. */
  readonly originalToken: string;
  readonly steerToken: string;
  /** The command the original prompt asks for, as the agent titles its tool call. */
  readonly command: string;
  /** Every marker of the original answer, in the order asked for. */
  readonly originalMarkers: readonly string[];
  /** The marker only the steer asks for. */
  readonly steerMarker: string;
}

export type ConcurrentSteerVerdict =
  | {
      readonly kind: "joined";
      readonly turnId: string;
      readonly acceptedAt: bigint;
      readonly toolCompletedAt: bigint;
      /** Whether the first request was answered while the steer was outstanding, as agy does. */
      readonly firstRequestAnsweredEarly: boolean;
    }
  | { readonly kind: "failed"; readonly reason: string }
  | { readonly kind: "inconclusive"; readonly reason: string };

const toolKindSchema = z.looseObject({ kind: z.literal("toolCall"), status: z.string() });

export interface ToolProgress {
  readonly itemId: string;
  readonly status: string;
  readonly sequence: bigint;
}

/** Each status the command's tool calls went through, in event order. */
export function toolProgress(events: readonly NumberedEvent[], command: string): ToolProgress[] {
  return events.flatMap(({ sequence, event }) => {
    if (event.kind !== "itemStarted" && event.kind !== "itemUpdated") return [];
    const kind = toolKindSchema.safeParse(event.item.kind);
    if (!kind.success || !event.item.text?.includes(command)) return [];
    return [{ itemId: event.item.itemId, status: kind.data.status, sequence }];
  });
}

export function decideConcurrentSteer(
  steer: ConcurrentSteer,
  events: readonly NumberedEvent[],
  wire: readonly WireEntry[],
): ConcurrentSteerVerdict {
  const failed = (reason: string): ConcurrentSteerVerdict => ({ kind: "failed", reason });
  const inconclusive = (reason: string): ConcurrentSteerVerdict => ({
    kind: "inconclusive",
    reason,
  });
  if (events.some(({ event }) => event.kind === "interactionRequested"))
    return inconclusive("the agent asked for an approval, so its tool did not run on its own");

  const sent = sentFrames(steer, wire);
  if (typeof sent === "string") return failed(sent);

  const history = reconstructTurns(events);
  if (history.kind === "rejected") return failed(history.reason);
  const [turn, ...others] = history.turns;
  if (turn === undefined) return failed("no turn started");
  if (others.length > 0)
    return failed(`${history.turns.length} turns ran, so the steer did not join the first`);
  if (turn.outcome?.kind !== "ended" || turn.outcome.stop_reason !== "endTurn")
    return failed("the turn did not end on its own");
  const [accepted, ...more] = history.acceptedInputs;
  if (accepted === undefined || more.length > 0 || accepted.turnId !== turn.turnId)
    return failed(`the turn accepted ${history.acceptedInputs.length} steers, not this one`);

  const progress = toolProgress(events, steer.command);
  if (new Set(progress.map((step) => step.itemId)).size !== 1)
    return inconclusive(`the agent did not run ${steer.command} exactly once`);
  if (progress.some((step) => step.status === "failed"))
    return failed("the running tool call was cut short");
  const completed = progress.find((step) => step.status === "completed");
  const endedAt = sequenceOf(events, (event) => event.kind === "turnEnded");
  if (completed === undefined || (endedAt !== null && endedAt < completed.sequence))
    return failed("the turn ended before its tool call finished");
  const acceptedAt = sequenceOf(events, (event) => event.kind === "inputAccepted");
  if (acceptedAt === null || acceptedAt > completed.sequence)
    return inconclusive("the steer arrived after the tool had finished");

  const answer = answerProblem(steer, agentReplyText(turn));
  if (answer !== null) return failed(answer);
  const effectAt = sequenceOf(
    events,
    (event) =>
      (event.kind === "itemStarted" || event.kind === "itemUpdated") &&
      event.item.kind.kind === "agentMessage" &&
      event.item.text?.includes(steer.steerMarker) === true,
  );
  if (effectAt === null || effectAt < completed.sequence)
    return failed("the steer was answered before the running tool finished");
  return {
    kind: "joined",
    turnId: turn.turnId,
    acceptedAt,
    toolCompletedAt: completed.sequence,
    firstRequestAnsweredEarly: sent.firstReply < sent.steerReply,
  };
}

function sequenceOf(
  events: readonly NumberedEvent[],
  match: (event: NumberedEvent["event"]) => boolean,
): bigint | null {
  return events.find(({ event }) => match(event))?.sequence ?? null;
}

/** The whole original answer in order, then the steer's own marker. */
function answerProblem(steer: ConcurrentSteer, reply: string): string | null {
  let position = 0;
  for (const marker of steer.originalMarkers) {
    const found = reply.indexOf(marker, position);
    if (found < 0) return `the original answer is missing ${marker} or gives it out of order`;
    position = found + marker.length;
  }
  if (!reply.includes(steer.steerMarker)) return "the steer had no effect on the answer";
  if (reply.indexOf(steer.steerMarker) < position)
    return "the steer's text came before the original answer was complete";
  return null;
}

/** Exactly the original and one concurrent prompt reached the agent, and both were answered. */
function sentFrames(
  steer: ConcurrentSteer,
  allWire: readonly WireEntry[],
): { readonly firstReply: number; readonly steerReply: number } | string {
  const wire = allWire.filter(
    (entry) => entry.sessionId === steer.sessionId && entry.disposition === "forwarded",
  );
  const toAgent = wire.filter((entry) => entry.direction === "hostToAgent");
  if (toAgent.some((entry) => entry.method === "session/cancel"))
    return "the Router cancelled the running turn";
  if (toAgent.some((entry) => entry.method === "_session/steering"))
    return "the Router sent a steering extension the agent does not offer";
  const prompts = toAgent.filter((entry) => entry.method === "session/prompt");
  const [first, second, ...rest] = prompts;
  if (
    first === undefined ||
    second === undefined ||
    rest.length > 0 ||
    !carries(first, steer.originalToken) ||
    !carries(second, steer.steerToken)
  )
    return `${prompts.length} prompts reached the agent, not the original and then the steer`;
  const reply = (request: WireEntry): WireEntry | undefined =>
    wire.find(
      (entry) =>
        entry.direction === "agentToHost" &&
        entry.method === "session/prompt" &&
        entry.sequence > request.sequence &&
        entry.frame?.id != null &&
        entry.frame.id === request.frame?.id,
    );
  const firstReply = reply(first);
  const steerReply = reply(second);
  if (firstReply === undefined || steerReply === undefined)
    return "a prompt was never answered by the agent";
  if (firstReply.sequence < second.sequence)
    return "the original prompt had already been answered when the steer was sent";
  return { firstReply: firstReply.sequence, steerReply: steerReply.sequence };
}

function carries(entry: WireEntry, token: string): boolean {
  return entry.frame?.params?.prompt?.some((block) => block.text?.includes(token)) === true;
}
