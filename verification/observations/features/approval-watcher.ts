import { z } from "zod";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import type { RouterCli } from "./router-cli.ts";

const pageSchema = z.object({
  value: z.object({
    items: z.array(
      z.object({
        requestId: z.string(),
        sessionId: z.string(),
        state: z.object({ kind: z.string() }),
      }),
    ),
    next: z.string().nullish(),
  }),
});
const paths = z.array(z.object({ path: z.string() })).optional();
const offerSchema = z.object({
  title: z.string(),
  tool: z.string().nullish(),
  kind: z.string().optional(),
  subject: z.string().nullish(),
  description: z.string().nullish(),
  input: z
    .discriminatedUnion("kind", [
      z.object({ kind: z.literal("reported"), json: z.string() }),
      z.object({ kind: z.literal("notReported") }),
    ])
    .optional(),
  texts: z.array(z.string()).optional(),
  locations: paths,
  changes: paths,
  options: z
    .array(z.object({ id: z.number(), effect: z.string(), lasts: z.unknown() }).readonly())
    .readonly(),
});
const requestSchema = z.object({ value: z.object({ view: z.object({ offer: offerSchema }) }) });
export type ApprovalOfferView = z.infer<typeof offerSchema>;
const questionOfferSchema = z.object({
  prompt: z.string(),
  fields: z.array(
    z.object({
      kind: z.literal("singleChoice"),
      fieldId: z.number(),
      options: z.array(z.object({ optionId: z.number(), label: z.string() })),
    }),
  ),
});
const questionRequestSchema = z.object({
  value: z.object({
    view: z.object({
      kind: z.literal("providerQuestion"),
      state: z.object({ kind: z.literal("waiting") }),
      offer: questionOfferSchema,
    }),
  }),
});
export type QuestionOfferView = z.infer<typeof questionOfferSchema>;
export interface WaitingSummary {
  readonly requestId: string;
  readonly sessionId: string;
}
export interface RouterToolApprovalScope {
  readonly marks: readonly string[];
  readonly sessionIds?: readonly string[];
  readonly pollMs?: number;
}

export async function* waitingRequests(cli: RouterCli): AsyncGenerator<WaitingSummary> {
  let cursor: string | null | undefined;
  do {
    const from = cursor == null ? [] : ["--cursor", cursor];
    const page = pageSchema.parse(await cli.call(["approval", "list", ...from]));
    for (const { requestId, sessionId, state } of page.value.items) {
      if (state.kind === "waiting") yield { requestId, sessionId };
    }
    cursor = page.value.next;
  } while (cursor != null);
}

export async function readApprovalOffer(
  cli: RouterCli,
  requestId: string,
): Promise<ApprovalOfferView | undefined> {
  const request = requestSchema.safeParse(await cli.call(["approval", "read", requestId]));
  return request.success ? request.data.value.view.offer : undefined;
}

export async function readQuestionOffer(
  cli: RouterCli,
  requestId: string,
): Promise<QuestionOfferView | undefined> {
  const request = questionRequestSchema.safeParse(await cli.call(["approval", "read", requestId]));
  return request.success ? request.data.value.view.offer : undefined;
}

export function findQuestionChoice(
  offer: QuestionOfferView,
  expectedLabel: string,
): { readonly fieldId: number; readonly optionId: number } | undefined {
  for (const field of offer.fields) {
    const choice = field.options.find(({ label }) => label === expectedLabel);
    if (choice !== undefined) return { fieldId: field.fieldId, optionId: choice.optionId };
  }
  return undefined;
}

export function offerSearchText(offer: ApprovalOfferView): string {
  return [
    offer.title,
    offer.tool,
    offer.subject,
    offer.description,
    offer.input?.kind === "reported" ? offer.input.json : undefined,
    ...(offer.texts ?? []),
    ...(offer.locations ?? []).map(({ path }) => path),
    ...(offer.changes ?? []).map(({ path }) => path),
  ]
    .filter(Boolean)
    .join(" ");
}

export function findAllowOnceAndDecline(
  options: ApprovalOfferView["options"],
): { readonly allowOnce: number; readonly decline: number } | undefined {
  const allow = options.find(
    ({ effect, lasts }) =>
      effect === "allow" &&
      typeof lasts === "object" &&
      lasts !== null &&
      "kind" in lasts &&
      lasts.kind === "thisRequest",
  );
  const decline = options.find(({ effect }) => effect === "decline");
  if (allow === undefined || decline === undefined) return undefined;
  return { allowOnce: allow.id, decline: decline.id };
}

const ROUTER_SERVER = "(?:agent-)?router-(?:session|coordination|workspace)(?:_[0-9a-f]{8})?";
const ROUTER_SERVER_RE = new RegExp(`^${ROUTER_SERVER}$`, "u");
const ROUTER_TOOL_RE = new RegExp(`^${ROUTER_SERVER}/\\S+$`, "u");
const ROUTER_TITLE_RE = new RegExp(`^Run ${ROUTER_SERVER}/\\S+$`, "u");
const AGY_DIRECT_TOOL_RE = new RegExp(`^mcp_${ROUTER_SERVER}_[a-z][a-z0-9_]*$`, "u");
const CALL_MCP_TOOL_KEYS: ReadonlySet<string> = new Set(["ServerName", "ToolName", "Arguments"]);

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasPathTargets(offer: ApprovalOfferView): boolean {
  return (offer.locations?.length ?? 0) > 0 || (offer.changes?.length ?? 0) > 0;
}

function isAntigravityDispatchedRouterOffer(offer: ApprovalOfferView): boolean {
  if (offer.kind !== undefined && offer.kind !== "execute" && offer.kind !== "other") return false;
  if (hasPathTargets(offer) || offer.input?.kind !== "reported") return false;
  let parsed: unknown;
  try {
    parsed = JSON.parse(offer.input.json);
  } catch {
    return false;
  }
  if (!isPlainObject(parsed)) return false;
  if (!Object.keys(parsed).every((key) => CALL_MCP_TOOL_KEYS.has(key))) return false;
  const server = parsed.ServerName;
  const tool = parsed.ToolName;
  if (typeof server !== "string" || !ROUTER_SERVER_RE.test(server)) return false;
  if (typeof tool !== "string" || !/^\S+$/u.test(tool)) return false;
  if (offer.title !== `MCP Tool ${tool}`) return false;
  if ("Arguments" in parsed && !isPlainObject(parsed.Arguments)) return false;
  return true;
}

function isAntigravityDirectRouterOffer(offer: ApprovalOfferView, tool: string): boolean {
  if (offer.kind !== undefined && offer.kind !== "other") return false;
  if (hasPathTargets(offer)) return false;
  return offer.title === `Run ${tool}`;
}

export function isRouterMcpToolOffer(offer: ApprovalOfferView): boolean {
  if (offer.tool != null && offer.tool !== "") {
    if (ROUTER_TOOL_RE.test(offer.tool)) return true;
    if (offer.tool === "call_mcp_tool") return isAntigravityDispatchedRouterOffer(offer);
    if (AGY_DIRECT_TOOL_RE.test(offer.tool)) {
      return isAntigravityDirectRouterOffer(offer, offer.tool);
    }
    return false;
  }
  if (offer.kind === "execute") return false;
  return ROUTER_TITLE_RE.test(offer.title);
}

export function matchesScopedRouterToolOffer(
  offer: ApprovalOfferView,
  scope: RouterToolApprovalScope,
  summarySessionId: string,
): boolean {
  if (!isRouterMcpToolOffer(offer)) return false;
  const text = offerSearchText(offer);
  if (scope.sessionIds?.some((id) => id !== "" && (summarySessionId === id || text.includes(id)))) {
    return true;
  }
  return scope.marks.some((mark) => mark !== "" && text.includes(mark));
}

export interface RouterToolApprovalOutcome<T> {
  readonly value: T;
  readonly answeredCount: number;
  readonly matchedSessionIds: readonly string[];
}

export function withApprovalNote(observed: string, answeredCount: number): string {
  if (answeredCount === 0) return observed;
  const noun = answeredCount === 1 ? "approval" : "approvals";
  return `${observed} (${answeredCount} Router tool ${noun} answered)`;
}

export async function withRouterToolApprovals<T>(
  cli: RouterCli,
  scope: RouterToolApprovalScope,
  work: () => Promise<T>,
): Promise<RouterToolApprovalOutcome<T>> {
  const matchedSessionIds = new Set<string>();
  let answeredCount = 0;
  let lastError: string | undefined;
  function recordError(error: unknown): void {
    lastError = error instanceof Error ? error.message : String(error);
  }
  const ignored = new Set<string>();
  try {
    for await (const { requestId } of waitingRequests(cli)) ignored.add(requestId);
  } catch (error) {
    // Without a complete snapshot we cannot distinguish old requests from new ones.
    recordError(error);
  }
  const answered = new Set<string>();
  const stop = Promise.withResolvers<void>();
  let stopped = lastError !== undefined;

  async function poll(): Promise<void> {
    for await (const { requestId, sessionId } of waitingRequests(cli)) {
      if (stopped) return;
      if (ignored.has(requestId) || answered.has(requestId)) continue;
      const offer = await readApprovalOffer(cli, requestId).catch((error: unknown) => {
        recordError(error);
        return undefined;
      });
      if (stopped) return;
      if (offer === undefined || !matchesScopedRouterToolOffer(offer, scope, sessionId)) continue;
      const choice = findAllowOnceAndDecline(offer.options);
      if (choice === undefined) continue;
      answered.add(requestId);
      if (sessionId !== "") matchedSessionIds.add(sessionId);
      try {
        await cli.call(["approval", "decide", requestId, "--option", String(choice.allowOnce)]);
        answeredCount++;
      } catch (error) {
        recordError(error);
      }
    }
  }

  async function watch(): Promise<void> {
    while (!stopped) {
      await poll().catch(recordError);
      if (!stopped) await Promise.race([runtimeClock.delay(scope.pollMs ?? 2_000), stop.promise]);
    }
  }
  const watcher = watch();
  try {
    let value: T;
    try {
      value = await work();
    } finally {
      stopped = true;
      stop.resolve();
      await watcher;
    }
    return { value, answeredCount, matchedSessionIds: [...matchedSessionIds] };
  } catch (error) {
    if (lastError === undefined) throw error;
    const workMsg = error instanceof Error ? error.message : String(error);
    throw new Error(`${workMsg}; approval watcher error: ${lastError}`, { cause: error });
  }
}
