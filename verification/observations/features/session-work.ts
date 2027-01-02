import { randomBytes } from "node:crypto";
import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import {
  bareResyncMarkerSchema,
  eventTooLargeSchema,
  snapshotEndSchema,
} from "../shared/observation-control-records.ts";
import {
  lastJsonLine,
  RouterRefusal,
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
const steeredPromptSchema = z.object({
  kind: z.literal("completed"),
  target: sessionRefSchema,
  settlement: z.object({
    target: sessionRefSchema,
    detail: z.discriminatedUnion("kind", [
      z.strictObject({ kind: z.literal("providerSteered"), turnApprover: z.unknown().optional() }),
      z.strictObject({ kind: z.literal("providerSteerStartedTurn"), turnId: z.string().min(1) }),
    ]),
  }),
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
type SteeredPrompt = { kind: "steered"; session: SessionRef; turnId?: string };
type PromptAnswer = { kind: "finished"; turn: FinishedTurn } | SteeredPrompt;

function parsePromptAnswer(answer: unknown): PromptAnswer {
  const wrapped = promptWrapper.safeParse(answer);
  const raw = wrapped.success ? wrapped.data.prompt : answer;
  const unfinished = unfinishedSchema.safeParse(raw);
  if (unfinished.success) {
    const { kind, operationId } = unfinished.data;
    throw new Error(
      `the turn did not finish in time (${kind}${operationId ? `, operation ${operationId}` : ""})`,
    );
  }
  const parsed = settledPromptSchema.safeParse(raw);
  if (parsed.success) {
    const {
      target: session,
      settlement: { stopReason, detail },
    } = parsed.data;
    // The programs' protocol says "endTurn"; Codex's own says "completed".
    if (stopReason !== "endTurn" && stopReason !== "completed") {
      throw new Error(`the turn ended with ${stopReason}: ${reasonsIn(detail).join("; ")}`);
    }
    if (detail.kind !== "providerSteered" && detail.kind !== "providerSteerStartedTurn") {
      return { kind: "finished", turn: { session, answer: detail.output?.text ?? "" } };
    }
  }
  const steer = steeredPromptSchema.safeParse(raw);
  if (!steer.success) {
    const kind = z.object({ kind: z.string() }).safeParse(raw);
    const reason =
      reasonsIn(answer).join("; ") || (kind.success ? kind.data.kind : "unknown answer");
    throw new Error(`unexpected turn answer: ${reason}`);
  }
  const {
    target: session,
    settlement: { detail, target },
  } = steer.data;
  if (
    session.sessionId !== target.sessionId ||
    session.endpoint.endpointId !== target.endpoint.endpointId ||
    session.endpoint.serviceId !== target.endpoint.serviceId
  ) {
    throw new Error("unexpected turn answer: mismatched steer target");
  }
  return detail.kind === "providerSteered"
    ? { kind: "steered", session }
    : { kind: "steered", session, turnId: detail.turnId };
}

export function finishedTurn(answer: unknown): FinishedTurn {
  const parsed = parsePromptAnswer(answer);
  if (parsed.kind === "steered") throw new Error("unexpected turn answer: completed");
  return parsed.turn;
}

// The CLI decodes JSON numbers, unlike the bigint observation ledger.
const positionSchema = z.number().int().nonnegative();
const cursorSchema = z.strictObject({ epoch: positionSchema, afterSequence: positionSchema });
type ObservationCursor = z.infer<typeof cursorSchema>;
const observationSchema = z.object({
  events: z.array(z.unknown()),
  endReason: z.string(),
  epoch: positionSchema.optional(),
  continuationGap: z.boolean().optional(),
});
const outcomeSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.literal("ended"),
    stop_reason: z.union([z.string(), z.strictObject({ unknown: z.string() })]),
    local_cause: z.unknown().optional(),
  }),
  z.strictObject({ kind: z.literal("lost"), reason: z.string() }),
]);
const sessionEventSchema = z.discriminatedUnion("kind", [
  z.strictObject({
    kind: z.enum(["turnStarted", "inputAccepted"]),
    turnId: z.string(),
    inputId: z.string(),
  }),
  z.strictObject({
    kind: z.enum(["itemStarted", "itemUpdated"]),
    item: z.object({
      itemId: z.string(),
      kind: z.object({ kind: z.string() }),
      text: z.string().nullish(),
    }),
  }),
  z.strictObject({ kind: z.literal("turnEnded"), turnId: z.string(), outcome: outcomeSchema }),
  z.strictObject({ kind: z.literal("resyncRequired"), replayEpoch: positionSchema }),
  z.object({
    kind: z.enum([
      "itemCompleted",
      "interactionRequested",
      "interactionResolved",
      "stateChanged",
      "capabilitiesChanged",
      "settingsChanged",
    ]),
  }),
]);
const recordSchema = z.union([
  z.strictObject({ sequence: positionSchema, event: sessionEventSchema }),
  snapshotEndSchema.extend({ cursor: cursorSchema }),
  bareResyncMarkerSchema,
  eventTooLargeSchema.extend({ sequence: positionSchema, itemId: z.string().nullable() }),
]);

interface ObservedTurn {
  acceptedSteer: boolean;
  matchedRequest: boolean;
  readonly agentItems: Map<string, string>;
  readonly postSteerAgentItems: Map<string, string>;
}

function turnAnswer(turn: ObservedTurn, outcome: z.infer<typeof outcomeSchema>): string {
  if (outcome.kind === "lost") throw new Error(`the steered turn was lost: ${outcome.reason}`);
  const reason = outcome.stop_reason;
  if (reason !== "endTurn" && reason !== "completed") {
    throw new Error(
      `the steered turn ended with ${typeof reason === "string" ? reason : reason.unknown}`,
    );
  }
  const items = turn.postSteerAgentItems.size ? turn.postSteerAgentItems : turn.agentItems;
  return [...items.values()].join("");
}

class SteeredTurnTracker {
  private readonly turns = new Map<string, ObservedTurn>();
  private activeId: string | undefined;
  private targetId: string | undefined;
  private live = false;

  constructor(knownTurnId: string | undefined) {
    this.targetId = knownTurnId;
  }

  private turnFor(turnId: string): ObservedTurn {
    let turn = this.turns.get(turnId);
    if (!turn) {
      turn = {
        acceptedSteer: false,
        matchedRequest: false,
        agentItems: new Map(),
        postSteerAgentItems: new Map(),
      };
      this.turns.set(turnId, turn);
    }
    return turn;
  }

  // A result limit can split replay mid-turn. Only snapshotEnd proves it is still open.
  snapshotEnded(): void {
    this.live = true;
    if (this.activeId === undefined) return;
    const turn = this.turnFor(this.activeId);
    if (turn.acceptedSteer || turn.matchedRequest) this.targetId ??= this.activeId;
  }

  observe(event: z.infer<typeof sessionEventSchema>, request: string): string | undefined {
    if (this.targetId !== undefined && "turnId" in event && event.turnId !== this.targetId) {
      // Items have no turn ID. Never attach another turn's output to the selected turn.
      if (event.kind === "turnStarted") this.activeId = undefined;
      return undefined;
    }
    switch (event.kind) {
      case "turnStarted":
        this.activeId = event.turnId;
        break;
      case "inputAccepted":
        this.turnFor(event.turnId).acceptedSteer = true;
        if (this.live) {
          this.targetId ??= event.turnId;
          this.activeId = event.turnId;
        }
        break;
      case "itemStarted":
      case "itemUpdated": {
        const { itemId, kind, text } = event.item;
        if (this.activeId === undefined || text == null) break;
        const turn = this.turnFor(this.activeId);
        if (kind.kind === "userMessage" && text === request) {
          turn.matchedRequest = true;
          if (this.live) this.targetId ??= this.activeId;
        }
        if (kind.kind === "agentMessage") {
          turn.agentItems.set(itemId, text);
          if (turn.acceptedSteer || turn.matchedRequest) turn.postSteerAgentItems.set(itemId, text);
        }
        break;
      }
      case "turnEnded": {
        const turn = this.turnFor(event.turnId);
        this.turns.delete(event.turnId);
        if (this.activeId === event.turnId) this.activeId = undefined;
        // An already closed turn needs both signals unless the provider named it.
        if (turn.acceptedSteer && turn.matchedRequest) this.targetId ??= event.turnId;
        if (event.turnId === this.targetId) return turnAnswer(turn, event.outcome);
        break;
      }
    }
    return undefined;
  }
}

interface PromptWait {
  readonly request: string;
  readonly timeoutSeconds: number;
}

function settlePromptAnswer(
  cli: RouterCli,
  answer: unknown,
  wait: PromptWait,
): FinishedTurn | Promise<FinishedTurn> {
  const prompt = parsePromptAnswer(answer);
  return prompt.kind === "finished" ? prompt.turn : waitForSteeredTurn(cli, prompt, wait);
}

async function waitForSteeredTurn(
  cli: RouterCli,
  { session, turnId }: SteeredPrompt,
  { request, timeoutSeconds }: PromptWait,
): Promise<FinishedTurn> {
  const deadline = runtimeClock.monotonicNow() + timeoutSeconds * 1000;
  let tracker = new SteeredTurnTracker(turnId);
  let cursor: ObservationCursor | undefined;
  for (;;) {
    const started = runtimeClock.monotonicNow();
    const remainingMs = deadline - started;
    if (remainingMs <= 0)
      throw new Error(`the steered turn did not finish within ${timeoutSeconds} s`);
    const sliceSeconds = Math.max(1, Math.min(cursor ? 5 : 1, Math.ceil(remainingMs / 1000)));
    const stdout = await cli.text(
      [
        "events",
        "observe",
        "--attach",
        "--endpoint",
        session.endpoint.endpointId,
        "--session",
        session.sessionId,
        "--timeout-seconds",
        String(sliceSeconds),
        "--max-events",
        "4096",
        "--max-bytes",
        "1048576",
        ...(cursor
          ? ["--epoch", String(cursor.epoch), "--after-sequence", String(cursor.afterSequence)]
          : []),
      ],
      sliceSeconds + 35,
    );
    const page = observationSchema.parse(lastJsonLine(stdout));
    const records = page.events.map((record) => recordSchema.parse(record));
    if (
      page.endReason === "resyncRequired" ||
      records.some(
        (record) => ("event" in record ? record.event.kind : record.kind) === "resyncRequired",
      )
    ) {
      cursor = undefined;
      tracker = new SteeredTurnTracker(turnId);
      const now = runtimeClock.monotonicNow();
      const elapsed = now - started;
      if (now < deadline && elapsed < 1000) await runtimeClock.delay(1000 - elapsed);
      continue;
    }
    const previousCursor = cursor;
    for (const record of records) {
      if ("sequence" in record) {
        const epoch = page.epoch ?? cursor?.epoch;
        if (epoch !== undefined) cursor = { epoch, afterSequence: record.sequence };
        if (!("event" in record)) continue;
        const answer = tracker.observe(record.event, request);
        if (answer !== undefined) return { session, answer };
      } else if (record.kind === "snapshotEnd") {
        cursor = record.cursor;
        tracker.snapshotEnded();
      }
    }
    if (page.endReason === "backendDisconnected")
      throw new Error("the backend disconnected before the steered turn ended");
    if (page.endReason === "deadlineReached") {
      const now = runtimeClock.monotonicNow();
      const elapsed = now - started;
      if (now < deadline && elapsed < sliceSeconds * 1000)
        await runtimeClock.delay(sliceSeconds * 1000 - elapsed);
    } else if (page.endReason === "resultLimitReached") {
      if (
        !cursor ||
        (previousCursor !== undefined &&
          cursor.epoch === previousCursor.epoch &&
          cursor.afterSequence <= previousCursor.afterSequence)
      ) {
        throw new Error(
          "cannot continue observing the steered turn: resultLimitReached without cursor progress",
        );
      }
    } else {
      throw new Error(`cannot continue observing the steered turn: ${page.endReason}`);
    }
  }
}

function callConversation(
  cli: RouterCli,
  args: readonly string[],
  timeoutSeconds?: number,
): Promise<unknown> {
  const endpointId = cli.target.callerEndpointId;
  if (endpointId === undefined) return cli.call(args, timeoutSeconds);
  // Even when the child runs on another Mac, the caller belongs to this Router.
  return cli.caller().then(({ serviceId, address }) => {
    const from: SessionRef = { endpoint: { serviceId, endpointId }, sessionId: address.sessionId };
    return cli.call([...args, "--from", JSON.stringify(from)], timeoutSeconds);
  });
}

export async function startAndAsk(
  cli: RouterCli,
  program: AgentProgram,
  settings: StartSettings,
  access: "workspace-write" | "write-restricted",
  request: string,
  timeoutSeconds = 240,
): Promise<FinishedTurn> {
  let answer: unknown;
  try {
    answer = await callConversation(
      cli,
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
    // Only the observation needs another await. Approval polling stops on prompt completion.
    const result = settlePromptAnswer(cli, answer, { request, timeoutSeconds });
    return result instanceof Promise ? await result : result;
  } catch (error) {
    // The session may exist although its first turn failed; it must not stay behind.
    const session =
      findSession(answer) ??
      (error instanceof RouterRefusal ? findSession(error.answer) : undefined);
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
  // For a second prompt Codex must be told the folder again; the other programs refuse it.
  const folderAgain =
    session.endpoint.endpointId === "codex-local" ? ["--cwd", cli.target.folder] : [];
  const answer = await callConversation(
    cli,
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
  return settlePromptAnswer(cli, answer, { request, timeoutSeconds });
}

export async function startWithoutMessage(
  cli: RouterCli,
  program: AgentProgram,
  settings: StartSettings,
  access: "workspace-write" | "write-restricted",
  timeoutSeconds = 120,
): Promise<SessionRef> {
  const answer = await callConversation(
    cli,
    [
      "conversation",
      "create",
      "--endpoint",
      program.endpoint,
      ...settingArguments(settings),
      "--access",
      access,
      "--cwd",
      cli.target.folder,
    ],
    timeoutSeconds,
  );
  return createdSchema.parse(answer).target;
}

export async function startOnOtherMac(
  cli: RouterCli,
  program: AgentProgram,
  machineId: string,
  folder: string,
): Promise<SessionRef> {
  const answer = await callConversation(
    cli,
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
  await callConversation(cli, closeSessionArguments(session, targetMachineId));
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
