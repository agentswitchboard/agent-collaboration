// The Router's own MCP servers reach the agent (V10 case 2, D84). The proof is a value the agent
// can only learn through them: the running Host's service epoch, which `endpoints_list` returns
// and no prompt, setting or sender identity carries.
//
// Transport: the ACP gate keeps injected server definitions out of its capture because they carry
// a bearer, so no frame shows the entry's type. The authenticated debug Host is built without a
// stdio bridge (authenticated-provider-debug-host.rs, `mcp_stdio_bridge: None`), and the Router
// then offers its servers over HTTP or not at all (mcp_http_server.rs `for_session`). An agent
// that advertises HTTP and answers with the epoch was therefore reached over HTTP.
import { z } from "zod";
import { foldObservationReads, type NumberedEvent } from "../observations/observation-ledger.ts";
import { agentReplyText, reconstructTurns } from "../observations/observation-turns.ts";
import { baseline, createSession, type CaseInputs, type CaseResult } from "./journey-cases.ts";
import { answered, observeUntilTurnsEnd, record } from "./journey-steps.ts";
import {
  control,
  isAgentReply,
  observed,
  preparePrompt,
  promptFrame,
  requireAdmission,
  startPrompt,
  waitForWire,
  waitOperation,
  wireEntries,
} from "./session-control-steps.ts";

const NAME = "routerMcpReach";
const TOOL = "endpoints_list";
/** Tool kinds that could find the epoch in the Host's own files instead. */
const OTHER_SOURCES = new Set(["execute", "read", "search", "fetch"]);

const mcpCapabilitySchema = z.looseObject({
  agentCapabilities: z.looseObject({
    mcpCapabilities: z.looseObject({ http: z.boolean().optional() }).optional(),
  }),
});
const toolItemSchema = z.looseObject({
  kind: z.literal("toolCall"),
  tool_kind: z.string(),
  status: z.string(),
});

export type RouterMcpReach =
  | { readonly kind: "reached"; readonly turnId: string }
  | { readonly kind: "failed" | "inconclusive"; readonly reason: string };

export function decideRouterMcpReach(
  events: readonly NumberedEvent[],
  serviceEpoch: string,
): RouterMcpReach {
  if (events.some(({ event }) => event.kind === "interactionRequested"))
    return { kind: "inconclusive", reason: "the agent asked for an approval before answering" };
  const history = reconstructTurns(events);
  if (history.kind === "rejected") return { kind: "failed", reason: history.reason };
  const [turn, ...others] = history.turns;
  if (turn === undefined || others.length > 0)
    return { kind: "failed", reason: `${history.turns.length} turns ran, not one` };
  if (turn.outcome?.kind !== "ended" || turn.outcome.stop_reason !== "endTurn")
    return { kind: "failed", reason: "the turn did not end on its own" };
  const tools = events.flatMap(({ event }) => {
    if (event.kind !== "itemStarted" && event.kind !== "itemUpdated") return [];
    const item = toolItemSchema.safeParse(event.item.kind);
    return item.success ? [{ ...item.data, title: event.item.text ?? "" }] : [];
  });
  const other = tools.find(
    (tool) => !tool.title.includes(TOOL) && OTHER_SOURCES.has(tool.tool_kind),
  );
  if (other !== undefined)
    return {
      kind: "inconclusive",
      reason: `the agent also used a tool of kind ${other.tool_kind}, which could have found the value`,
    };
  if (!tools.some((tool) => tool.title.includes(TOOL) && tool.status === "completed"))
    return { kind: "failed", reason: `the agent completed no ${TOOL} call` };
  if (!agentReplyText(turn).includes(serviceEpoch))
    return { kind: "failed", reason: "the answer is not this Host's service epoch" };
  return { kind: "reached", turnId: turn.turnId };
}

export async function routerMcpReachCase(inputs: CaseInputs): Promise<CaseResult> {
  const hello = await waitForWire(inputs, "initialize reply", isAgentReply("initialize"));
  const offered = mcpCapabilitySchema.parse(hello.frame?.result).agentCapabilities.mcpCapabilities;
  record(inputs.context, { step: "mcp-capability", offered: offered ?? null });
  if (offered?.http !== true)
    return {
      name: NAME,
      target: null,
      verdict: {
        kind: "inconclusive",
        reason: "the agent does not advertise HTTP MCP, the only form this Host can offer",
      },
    };
  const target = await createSession(inputs, "mcp-create", control(inputs).savedMode);
  const reads = [await baseline(inputs, "mcp-baseline", target)];
  const prompt = await preparePrompt(inputs, target, "mcp-prompt");
  const text = `Call the ${TOOL} tool of the router-session MCP server once. Reply with only the serviceEpoch value it returns. Do not run a shell command and do not read any file. [${prompt.token}]`;
  requireAdmission(
    await startPrompt(inputs, "mcp-prompt", target, { ...prompt, text }),
    prompt.operationId,
    target,
  );
  answered(await waitOperation(inputs, "mcp-prompt-wait", prompt.operationId), "the MCP prompt");
  await observeUntilTurnsEnd(inputs.context, "mcp-observe", target, reads, 1);
  const ledger = foldObservationReads(target, reads);
  if (ledger.kind !== "continuous") throw new Error(`the observation is ${ledger.kind}`);
  if (ledger.tooLarge.length > 0) throw new Error("an oversized event hid observed output");
  const epoch = inputs.plan.expectedServiceEpoch;
  const sent = wireEntries(inputs).filter(promptFrame(target, prompt.token));
  if (sent.length !== 1 || JSON.stringify(sent).includes(epoch))
    throw new Error("the prompt was not sent once, or already gave the agent the service epoch");
  const verdict = decideRouterMcpReach(ledger.events, epoch);
  record(inputs.context, { step: "mcp-verdict", target, verdict });
  if (verdict.kind !== "reached") return { name: NAME, target, verdict };
  return observed(
    NAME,
    target,
    `the agent called ${TOOL} over HTTP and returned this Host's epoch`,
  );
}
