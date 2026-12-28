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

export function isRouterMcpToolOffer(offer: ApprovalOfferView): boolean {
  return (
    /^(?:agent-)?router-(?:session|coordination|workspace)(?:_[0-9a-f]{8})?\//u.test(
      offer.tool ?? "",
    ) ||
    /^Run (?:agent-)?router-(?:session|coordination|workspace)(?:_[0-9a-f]{8})?\//u.test(
      offer.title,
    )
  );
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

export async function withRouterToolApprovals<T>(
  cli: RouterCli,
  scope: RouterToolApprovalScope,
  work: () => Promise<T>,
): Promise<T> {
  const ignored = new Set<string>();
  try {
    for await (const { requestId } of waitingRequests(cli)) ignored.add(requestId);
  } catch {
    // Without a complete snapshot we cannot distinguish old requests from new ones.
    return work();
  }
  const answered = new Set<string>();
  const stop = Promise.withResolvers<void>();
  let stopped = false;

  async function poll(): Promise<void> {
    for await (const { requestId, sessionId } of waitingRequests(cli)) {
      if (stopped) return;
      if (ignored.has(requestId) || answered.has(requestId)) continue;
      const offer = await readApprovalOffer(cli, requestId).catch(() => undefined);
      if (stopped) return;
      if (offer === undefined || !matchesScopedRouterToolOffer(offer, scope, sessionId)) continue;
      const choice = findAllowOnceAndDecline(offer.options);
      if (choice === undefined) continue;
      answered.add(requestId);
      await cli
        .call(["approval", "decide", requestId, "--option", String(choice.allowOnce)])
        .catch(() => undefined);
    }
  }

  async function watch(): Promise<void> {
    while (!stopped) {
      await poll().catch(() => undefined);
      if (!stopped) await Promise.race([runtimeClock.delay(scope.pollMs ?? 2_000), stop.promise]);
    }
  }
  const watcher = watch();
  try {
    return await work();
  } finally {
    stopped = true;
    stop.resolve();
    await watcher;
  }
}
