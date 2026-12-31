import { randomBytes } from "node:crypto";
import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import {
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
const promptAnswerSchema = z.union([
  z.looseObject({ prompt: settledPromptSchema }).transform((answer) => answer.prompt),
  settledPromptSchema,
]);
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
    return finishedTurn(answer);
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
      "240",
    ],
    260,
  );
  return finishedTurn(answer);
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
