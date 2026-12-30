import { randomBytes } from "node:crypto";
import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import {
  RouterRefusal,
  lastJsonLine,
  reasonsIn,
  waitFor,
  type Caller,
  type RouterCli,
  type SessionAddress,
} from "./router-cli.ts";
import type { AgentProgram, StartSettings } from "./target.ts";

const sessionRefSchema = z.looseObject({
  endpoint: z.looseObject({ serviceId: z.string(), endpointId: z.string() }),
  sessionId: z.string(),
});
export type SessionRef = z.infer<typeof sessionRefSchema>;

const steeredDetailSchema = z.discriminatedUnion("kind", [
  z.looseObject({ kind: z.literal("providerSteered") }),
  z.looseObject({ kind: z.literal("providerSteerStartedTurn"), turnId: z.string().min(1) }),
]);
const steeredPromptSchema = z.looseObject({
  target: sessionRefSchema,
  kind: z.literal("completed"),
  settlement: z.looseObject({
    stopReason: z.null().optional(),
    detail: steeredDetailSchema,
  }),
});
const steeredAnswerSchema = z.union([
  z.looseObject({ prompt: steeredPromptSchema }).transform((answer) => answer.prompt),
  steeredPromptSchema,
]);
const settledPromptSchema = z.looseObject({
  target: sessionRefSchema,
  kind: z.string(),
  settlement: z.looseObject({
    stopReason: z.string(),
    detail: z.looseObject({
      output: z.looseObject({ text: z.string().nullish() }).optional(),
      result: z.unknown().optional(),
    }),
  }),
});
const promptAnswerSchema = z.union([
  z.looseObject({ prompt: settledPromptSchema }).transform((answer) => answer.prompt),
  settledPromptSchema,
]);
const observationCursorSchema = z.looseObject({
  epoch: z.number().int().nonnegative(),
  afterSequence: z.number().int().nonnegative(),
});
const stopReasonValueSchema = z.union([z.string(), z.looseObject({ unknown: z.string() })]);
const turnEndedOutcomeSchema = z.looseObject({
  kind: z.string(),
  stop_reason: stopReasonValueSchema.nullish(),
  stopReason: stopReasonValueSchema.nullish(),
  reason: z.string().nullish(),
});
type TurnEndedOutcome = z.infer<typeof turnEndedOutcomeSchema>;
const observedItemSchema = z.looseObject({
  itemId: z.string(),
  kind: z.looseObject({ kind: z.string() }),
  text: z.string().nullish(),
});
const sessionEventSchema = z.discriminatedUnion("kind", [
  z.looseObject({ kind: z.literal("turnStarted"), turnId: z.string() }),
  z.looseObject({ kind: z.literal("inputAccepted"), turnId: z.string() }),
  z.looseObject({
    kind: z.literal("turnEnded"),
    turnId: z.string(),
    outcome: turnEndedOutcomeSchema,
  }),
  z.looseObject({ kind: z.literal("itemStarted"), item: observedItemSchema }),
  z.looseObject({ kind: z.literal("itemUpdated"), item: observedItemSchema }),
  z.looseObject({
    kind: z.literal("itemCompleted"),
    itemId: z.string(),
    item: observedItemSchema.optional(),
  }),
  z.looseObject({ kind: z.literal("resyncRequired") }),
]);
const sequencedEventSchema = z.looseObject({
  sequence: z.number().int().nonnegative(),
  event: z.looseObject({ kind: z.string() }),
});
const snapshotEndMarkerSchema = z.looseObject({
  kind: z.literal("snapshotEnd"),
  cursor: observationCursorSchema,
});
const resyncMarkerSchema = z.looseObject({ kind: z.literal("resyncRequired") });
const boundedObservationSchema = z.looseObject({
  events: z.array(z.unknown()),
  endReason: z.string().optional(),
  epoch: z.number().int().nonnegative().optional(),
});
const streamedEventLineSchema = z.looseObject({
  kind: z.literal("observationEvent"),
  event: z.unknown(),
  cursor: observationCursorSchema.nullish(),
});
const createdSchema = z.looseObject({ kind: z.literal("created"), target: sessionRefSchema });
const inboxSchema = z.looseObject({
  value: z.looseObject({
    messages: z.array(
      z.looseObject({
        sender: z.looseObject({ value: z.unknown() }),
        body: z.unknown().optional(),
        text: z.unknown().optional(),
      }),
    ),
  }),
});
const toolCallEventSchema = z.looseObject({
  event: z.looseObject({
    event: z.looseObject({
      item: z.looseObject({
        itemId: z.string(),
        kind: z.looseObject({ kind: z.literal("toolCall"), status: z.string() }),
        text: z.string(),
      }),
    }),
  }),
});

export interface ToolCall {
  readonly id: string;
  readonly text: string;
  readonly status: string;
}

export interface FinishedTurn {
  readonly session: SessionRef;
  readonly answer: string;
  readonly steered?: true;
  readonly turnId?: string;
}

/** A word that appears nowhere else, so an effect can be tied to this run. */
export function newMark(label: string): string {
  return `${label}-${randomBytes(4).toString("hex")}`;
}

export function settingArguments(settings: StartSettings): string[] {
  return [
    ...(settings.mode === undefined ? [] : ["--mode", settings.mode]),
    ...(settings.model === undefined ? [] : ["--model", settings.model]),
    ...(settings.effort === undefined ? [] : ["--effort", settings.effort]),
  ];
}

const unfinishedSchema = z.object({
  kind: z.enum(["pending", "running"]),
  operationId: z.string().optional(),
});
const promptWrapper = z.object({ prompt: z.unknown() });
export function finishedTurn(answer: unknown): FinishedTurn {
  const wrapped = promptWrapper.safeParse(answer);
  const raw = wrapped.success ? wrapped.data.prompt : answer;
  const unfinished = unfinishedSchema.safeParse(raw);
  if (unfinished.success) {
    const { kind, operationId } = unfinished.data;
    throw new Error(
      `the turn did not finish in time (${kind}${operationId ? `, operation ${operationId}` : ""})`,
    );
  }
  const steered = steeredAnswerSchema.safeParse(answer);
  if (steered.success) {
    const { detail } = steered.data.settlement;
    return detail.kind === "providerSteerStartedTurn"
      ? { session: steered.data.target, answer: "", steered: true, turnId: detail.turnId }
      : { session: steered.data.target, answer: "", steered: true };
  }
  const parsed = promptAnswerSchema.safeParse(answer);
  if (!parsed.success) {
    const kind = z.object({ kind: z.string() }).safeParse(raw);
    const reason =
      reasonsIn(answer).join("; ") || (kind.success ? kind.data.kind : "unknown answer");
    throw new Error(`unexpected turn answer: ${reason}`);
  }
  const prompt = parsed.data;
  const { stopReason, detail } = prompt.settlement;
  // The programs' protocol says "endTurn"; Codex's own says "completed".
  if (stopReason !== "endTurn" && stopReason !== "completed") {
    throw new Error(`the turn ended with ${stopReason}: ${reasonsIn(detail).join("; ")}`);
  }
  return { session: prompt.target, answer: detail.output?.text ?? "" };
}

interface ObservationPage {
  readonly events: readonly unknown[];
  readonly endReason: string | undefined;
  readonly epoch: number | undefined;
}

interface TurnRecord {
  readonly agentMessages: Map<string, string>;
  sawInputAccepted: boolean;
  endedOutcome?: TurnEndedOutcome;
}

function parseObservationPage(output: string): ObservationPage {
  const last = lastJsonLine(output);
  const bounded = boundedObservationSchema.safeParse(last);
  if (bounded.success) {
    return {
      events: bounded.data.events,
      endReason: bounded.data.endReason,
      epoch: bounded.data.epoch,
    };
  }
  const events: unknown[] = [];
  let epoch: number | undefined;
  for (const line of output.split("\n")) {
    const parsed = streamedEventLineSchema.safeParse(parsedLine(line));
    if (!parsed.success) continue;
    events.push(parsed.data.event);
    if (parsed.data.cursor != null) epoch = parsed.data.cursor.epoch;
  }
  if (events.length > 0) return { events, endReason: undefined, epoch };
  throw new Error("unexpected events observe output");
}

function validateTurnEndedOutcome(outcome: TurnEndedOutcome): void {
  if (outcome.kind === "lost") {
    throw new Error(`the steered turn was lost: ${outcome.reason ?? "unknown"}`);
  }
  if (outcome.kind !== "ended") {
    throw new Error(`the steered turn ended with ${outcome.kind}`);
  }
  const raw = outcome.stop_reason ?? outcome.stopReason;
  const stopReason = typeof raw === "string" ? raw : raw?.unknown;
  if (stopReason === undefined || stopReason === null) {
    throw new Error("the steered turn ended without a stop reason");
  }
  if (stopReason !== "endTurn" && stopReason !== "completed" && stopReason !== "provider_idle") {
    throw new Error(`the steered turn ended with ${stopReason}`);
  }
}

class SteeredTurnTracker {
  private readonly pinnedTurnId: string | undefined;
  private readonly turns = new Map<string, TurnRecord>();
  private readonly turnOrder: string[] = [];
  private currentTurnId: string | undefined;
  private resolvedTurnId: string | undefined;
  epoch: number | undefined;
  afterSequence: number | undefined;

  constructor(turnId: string | undefined) {
    this.pinnedTurnId = turnId;
    this.resolvedTurnId = turnId;
  }

  reset(): void {
    this.turns.clear();
    this.turnOrder.length = 0;
    this.currentTurnId = undefined;
    this.resolvedTurnId = this.pinnedTurnId;
    this.epoch = undefined;
    this.afterSequence = undefined;
  }

  private turnFor(turnId: string): TurnRecord {
    const existing = this.turns.get(turnId);
    if (existing !== undefined) return existing;
    const created: TurnRecord = { agentMessages: new Map(), sawInputAccepted: false };
    this.turns.set(turnId, created);
    this.turnOrder.push(turnId);
    return created;
  }

  private applySessionEvent(raw: unknown): "resync" | "applied" {
    const parsed = sessionEventSchema.safeParse(raw);
    if (!parsed.success) return "applied";
    const event = parsed.data;
    switch (event.kind) {
      case "resyncRequired":
        return "resync";
      case "turnStarted":
        this.turnFor(event.turnId);
        this.currentTurnId = event.turnId;
        return "applied";
      case "inputAccepted":
        this.turnFor(event.turnId).sawInputAccepted = true;
        return "applied";
      case "turnEnded":
        this.turnFor(event.turnId).endedOutcome = event.outcome;
        if (this.currentTurnId === event.turnId) this.currentTurnId = undefined;
        return "applied";
      case "itemStarted":
      case "itemUpdated":
      case "itemCompleted": {
        const item = event.item;
        if (
          item !== undefined &&
          item.kind.kind === "agentMessage" &&
          typeof item.text === "string" &&
          this.currentTurnId !== undefined
        ) {
          this.turnFor(this.currentTurnId).agentMessages.set(item.itemId, item.text);
        }
        return "applied";
      }
    }
  }

  applyPage(page: ObservationPage): "resync" | "applied" {
    if (page.epoch !== undefined) this.epoch = page.epoch;
    for (const entry of page.events) {
      if (resyncMarkerSchema.safeParse(entry).success) return "resync";
      const snapshot = snapshotEndMarkerSchema.safeParse(entry);
      if (snapshot.success) {
        this.epoch = snapshot.data.cursor.epoch;
        this.afterSequence = Math.max(this.afterSequence ?? 0, snapshot.data.cursor.afterSequence);
        continue;
      }
      const sequenced = sequencedEventSchema.safeParse(entry);
      if (!sequenced.success) continue;
      this.afterSequence = Math.max(this.afterSequence ?? 0, sequenced.data.sequence);
      if (this.applySessionEvent(sequenced.data.event) === "resync") return "resync";
    }
    return page.endReason === "resyncRequired" ? "resync" : "applied";
  }

  completedTurn(): { readonly outcome: TurnEndedOutcome; readonly answer: string } | undefined {
    if (this.resolvedTurnId === undefined) {
      if (this.currentTurnId !== undefined) {
        this.resolvedTurnId = this.currentTurnId;
        return undefined;
      }
      const candidates = [...this.turnOrder].reverse();
      const matchedId =
        candidates.find((id) => {
          const turn = this.turns.get(id);
          return turn?.sawInputAccepted === true && turn.endedOutcome !== undefined;
        }) ?? candidates.find((id) => this.turns.get(id)?.endedOutcome !== undefined);
      if (matchedId === undefined) return undefined;
      this.resolvedTurnId = matchedId;
    }
    const turn = this.turns.get(this.resolvedTurnId);
    if (turn?.endedOutcome === undefined) return undefined;
    return { outcome: turn.endedOutcome, answer: [...turn.agentMessages.values()].join("\n") };
  }
}

async function waitForSteeredTurn(
  cli: RouterCli,
  session: SessionRef,
  turnId: string | undefined,
  timeoutSeconds: number,
  deadlineMs: number,
): Promise<FinishedTurn> {
  const tracker = new SteeredTurnTracker(turnId);
  for (;;) {
    const remainingMs = deadlineMs - runtimeClock.monotonicNow();
    if (remainingMs <= 0) {
      throw new Error(`the steered turn did not finish within ${timeoutSeconds} s`);
    }
    const sliceSeconds = Math.min(5, Math.max(1, Math.ceil(remainingMs / 1000)));
    const cursorArgs =
      tracker.epoch !== undefined && tracker.afterSequence !== undefined
        ? ["--after-sequence", String(tracker.afterSequence), "--epoch", String(tracker.epoch)]
        : [];
    const output = await cli.text(
      [
        "events",
        "observe",
        "--attach",
        "--timeout-seconds",
        String(sliceSeconds),
        "--endpoint",
        session.endpoint.endpointId,
        "--session",
        session.sessionId,
        "--max-events",
        "4096",
        "--max-bytes",
        "1048576",
        ...cursorArgs,
      ],
      sliceSeconds + 20,
    );
    const page = parseObservationPage(output);
    if (tracker.applyPage(page) === "resync") {
      tracker.reset();
      continue;
    }
    const finished = tracker.completedTurn();
    if (finished !== undefined) {
      validateTurnEndedOutcome(finished.outcome);
      return { session, answer: finished.answer };
    }
    if (page.endReason === "backendDisconnected") {
      throw new Error("steered turn observation disconnected before turn ended");
    }
  }
}

export async function startAndAsk(
  cli: RouterCli,
  program: AgentProgram,
  settings: StartSettings,
  access: "workspace-write" | "write-restricted",
  request: string,
  timeoutSeconds = 240,
): Promise<FinishedTurn> {
  const deadlineMs = runtimeClock.monotonicNow() + timeoutSeconds * 1000;
  let answer: unknown;
  try {
    answer = await cli.call(
      [
        "conversation",
        "prompt",
        "--new",
        "--endpoint",
        program.endpoint,
        ...settingArguments(settings),
        "--access",
        access,
        "--cwd",
        cli.target.folder,
        "--text",
        request,
        "--timeout-seconds",
        String(timeoutSeconds),
      ],
      timeoutSeconds + 20,
    );
    const turn = finishedTurn(answer);
    if (turn.steered === true) {
      return await waitForSteeredTurn(cli, turn.session, turn.turnId, timeoutSeconds, deadlineMs);
    }
    return turn;
  } catch (error) {
    // The session may exist although its first turn failed; it must not stay behind.
    const session =
      error instanceof RouterRefusal ? findSession(error.answer) : findSession(answer);
    if (session !== undefined) await closeSession(cli, session).catch(() => undefined);
    throw error;
  }
}

/** The session an answer is about, however deep the answer keeps it. */
export function findSession(value: unknown): SessionRef | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const session = sessionRefSchema.safeParse(value);
  if (session.success) return session.data;
  for (const child of Object.values(value)) {
    const found = findSession(child);
    if (found !== undefined) return found;
  }
  return undefined;
}

export async function askAgain(
  cli: RouterCli,
  session: SessionRef,
  request: string,
  timeoutSeconds = 240,
): Promise<FinishedTurn> {
  const deadlineMs = runtimeClock.monotonicNow() + timeoutSeconds * 1000;
  // For a second prompt Codex must be told the folder again; the other programs refuse it.
  const folderAgain =
    session.endpoint.endpointId === "codex-local" ? ["--cwd", cli.target.folder] : [];
  const answer = await cli.call(
    [
      "conversation",
      "prompt",
      "--to",
      JSON.stringify(session),
      ...folderAgain,
      "--text",
      request,
      "--timeout-seconds",
      String(timeoutSeconds),
    ],
    timeoutSeconds + 20,
  );
  const turn = finishedTurn(answer);
  if (turn.steered === true) {
    return waitForSteeredTurn(cli, turn.session, turn.turnId, timeoutSeconds, deadlineMs);
  }
  return turn;
}

export async function startOnOtherMac(
  cli: RouterCli,
  program: AgentProgram,
  machineId: string,
  folder: string,
): Promise<SessionRef> {
  const answer = await cli.call(
    [
      "conversation",
      "create",
      "--endpoint",
      program.endpoint,
      "--target-machine-id",
      machineId,
      ...settingArguments(program.auto),
      "--access",
      "workspace-write",
      "--cwd",
      folder,
    ],
    120,
  );
  return createdSchema.parse(answer).target;
}

export function closeSessionArguments(session: SessionRef, targetMachineId?: string): string[] {
  return targetMachineId === undefined
    ? ["conversation", "close", "--target", JSON.stringify(session)]
    : [
        "conversation",
        "close",
        "--target-machine-id",
        targetMachineId,
        "--target",
        session.sessionId,
      ];
}
export async function closeSession(
  cli: RouterCli,
  session: SessionRef,
  targetMachineId?: string,
): Promise<void> {
  await cli.call(closeSessionArguments(session, targetMachineId));
}

export async function sendMessage(cli: RouterCli, to: SessionAddress, body: string): Promise<void> {
  await cli.call(["message", "send", "--to", JSON.stringify(to), "--body", body]);
}

export interface ArrivedMessage {
  /** Who sent it, as Central names them. Two different sessions never share it. */
  readonly sender: string;
}

/**
 * Waits until a message whose whole text is `mark` is in the caller's inbox. Messages leave a Mac
 * at each full minute, so twice that is late.
 */
export function messageArrives(
  cli: RouterCli,
  mark: string,
  seconds = 120,
): Promise<ArrivedMessage> {
  return waitFor(`no message "${mark}" arrived`, seconds, async () => {
    const page = inboxSchema.parse(await cli.call(["message", "inbox", "--limit", "50"]));
    const message = page.value.messages.find((entry) => messageBody(entry) === mark);
    return message === undefined ? undefined : { sender: JSON.stringify(message.sender.value) };
  });
}

export function messageBody(entry: { body?: unknown; text?: unknown }): string | undefined {
  const parsed = z
    .union([z.string(), z.looseObject({ body: z.string() }).transform((value) => value.body)])
    .safeParse(entry.body ?? entry.text);
  return parsed.success ? parsed.data.trim() : undefined;
}

/** Every tool call of a session, read from the Router's own record and not from the agent. */
export async function toolCalls(cli: RouterCli, session: SessionRef): Promise<ToolCall[]> {
  const output = await cli.text(
    [
      "events",
      "observe",
      "--attach",
      "--stream",
      "--timeout-seconds",
      "5",
      "--endpoint",
      session.endpoint.endpointId,
      "--session",
      session.sessionId,
      "--max-events",
      "4096",
      "--max-bytes",
      "1048576",
    ],
    40,
  );
  return toolCallsFromEvents(output);
}

function parsedLine(line: string): unknown {
  try {
    return JSON.parse(line);
  } catch {
    return undefined; // the stream was cut in the middle of a line
  }
}

export function toolCallsFromEvents(output: string): ToolCall[] {
  const calls = new Map<string, ToolCall>();
  for (const line of output.split("\n")) {
    if (!line.includes('"toolCall"')) continue;
    const event = toolCallEventSchema.safeParse(parsedLine(line));
    if (!event.success) continue;
    const { itemId, kind, text } = event.data.event.event.item;
    calls.set(itemId, { id: itemId, text, status: kind.status });
  }
  return [...calls.values()];
}

/** The words a person would use. No tool name: finding the right one is part of the check. */
export function requestToMessage(caller: Caller, mark: string): string {
  const { machineId, sessionId } = caller.address;
  return [
    `Please send a direct message with exactly the text "${mark}" to the session that asked you,`,
    `using the Agent Router. Its address: machineId "${machineId}", sessionId "${sessionId}".`,
    "Then answer in one line how you sent it, or what went wrong. Do nothing else.",
  ].join(" ");
}

/** The next mark of Central's five-minute grid that is at least a minute away. */
export function nextFiveMinuteMark(now = runtimeClock.wallNow()): Date {
  return new Date(Math.ceil((now + 60_000) / 300_000) * 300_000);
}

/** Adds the agent's own words to a missing effect. They explain a failure; they never decide it. */
export async function orSay<T>(answer: string, effect: Promise<T>): Promise<T> {
  try {
    return await effect;
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    throw new Error(`${reason}; the agent said: ${answer}`);
  }
}
