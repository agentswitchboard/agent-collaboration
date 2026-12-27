import { isAbsolute } from "node:path";
import { z } from "zod";
import { PROTECTED_PORTS } from "../mcp-control/transport/streaming-mcp-client.ts";

const absolutePathSchema = z.string().refine(isAbsolute, "absolute path required");

export const clientKindSchema = z.enum(["claude", "antigravity", "codex"]);
export type ClientKind = z.infer<typeof clientKindSchema>;

export const runModeSchema = z.enum(["full", "old-code-probe", "refusals-only"]);
export type RunMode = z.infer<typeof runModeSchema>;

export const interactiveChatsPlanSchema = z.strictObject({
  hostBinary: absolutePathSchema,
  providerExecutable: absolutePathSchema.optional(),
  providerArguments: z.array(z.string()).optional(),
  runDirectory: absolutePathSchema,
  evidenceDirectory: absolutePathSchema,
  clients: z.array(clientKindSchema).min(1),
  mode: runModeSchema.default("full"),
  clientBinaries: z
    .strictObject({
      claude: absolutePathSchema.optional(),
      antigravity: absolutePathSchema.optional(),
      codex: absolutePathSchema.optional(),
    })
    .optional(),
  turnTimeoutMs: z.number().int().min(5_000).max(600_000).default(120_000),
  allowedNotTried: z.array(z.string().min(1)).default([]),
  deadline: z.iso.datetime(),
});
export type InteractiveChatsPlan = z.infer<typeof interactiveChatsPlanSchema>;

export const admitResultSchema = z.discriminatedUnion("status", [
  z.strictObject({
    status: z.literal("admitted"),
    sessionId: z.string().min(1),
    centralSessionId: z.string().min(1),
    workspaceId: z.string().min(1),
    harness: z.string().min(1),
    endpointId: z.string().min(1),
    alreadyAdmitted: z.boolean(),
    machineId: z.string().nullable(),
    approvalId: z.string().nullable(),
  }),
  z.strictObject({
    status: z.literal("pendingApproval"),
    approvalId: z.string().min(1),
    sessionId: z.string().min(1),
    workspaceId: z.string().min(1),
    harness: z.string().min(1),
    endpointId: z.string().min(1),
  }),
  z.strictObject({
    status: z.literal("error"),
    message: z.string().min(1),
  }),
]);
export type AdmitResult = z.infer<typeof admitResultSchema>;

export interface McpEndpoints {
  readonly session: string;
  readonly coordination: string;
  readonly workspace: string;
}

export interface HostPublication {
  readonly serviceId: string;
  readonly serviceEpoch: string;
  readonly machineId: string;
  readonly workspaceId: string;
  readonly parentSessionId: string;
  readonly parentEndpointId: string;
  readonly endpoints: McpEndpoints;
}

export interface ObservedToolCall {
  readonly turnIndex: number;
  readonly stepId: string;
  readonly client: ClientKind;
  readonly toolName: string;
  readonly serverName?: string | undefined;
  readonly arguments: unknown;
  readonly isError: boolean;
  readonly structuredContent?: unknown;
  readonly rawResultText: string;
  readonly outcomeKind: "worked" | "refused" | "driverFault" | "unknown";
  readonly structuredKind?: string | undefined;
  readonly refusalSummary?: string | undefined;
}

export interface TurnObservation {
  readonly turnIndex: number;
  readonly stepId: string;
  readonly evidenceFile: string;
  readonly sessionId?: string | undefined;
  readonly toolCalls: readonly ObservedToolCall[];
  readonly completed: boolean;
  readonly harnessError?: string | undefined;
}

export interface CellVerdict {
  readonly status: "worked" | "refused" | "driver-fault" | "unknown" | "not-tried";
  readonly detail: string;
  readonly structuredKind?: string | undefined;
  readonly evidenceFile: string;
}

export interface ClientJourneyReport {
  readonly client: ClientKind;
  readonly oneProcessAllTurns: boolean;
  readonly sessionId: string | null;
  readonly admitResult: AdmitResult | null;
  readonly turns: readonly TurnObservation[];
  readonly postRestartTurns: readonly TurnObservation[];
  readonly cells: Readonly<Record<string, CellVerdict>>;
}

export interface RefusalProbeResult {
  readonly name: string;
  readonly passed: boolean;
  readonly detail: string;
  readonly evidenceFile: string;
}

export interface InteractiveChatsReport {
  readonly mode: RunMode;
  readonly hostBinary: string;
  readonly runDirectory: string;
  readonly evidenceDirectory: string;
  readonly allowedNotTried: readonly string[];
  readonly unexpectedNotTried: readonly string[];
  readonly driverFaults: readonly string[];
  readonly failedAdmissions: readonly string[];
  readonly failedCells: readonly string[];
  readonly failedRefusals: readonly string[];
  readonly clients: readonly ClientJourneyReport[];
  readonly refusals: readonly RefusalProbeResult[];
}

export function assertIsolatedPlainMcpUrl(rawUrl: string, expectedPath: string): string {
  const parsed = new URL(rawUrl);
  const port = Number(parsed.port);
  if (
    parsed.protocol !== "http:" ||
    parsed.hostname !== "127.0.0.1" ||
    !Number.isInteger(port) ||
    port <= 0 ||
    PROTECTED_PORTS.has(port) ||
    parsed.pathname !== expectedPath ||
    parsed.search !== "" ||
    parsed.hash !== "" ||
    parsed.username !== "" ||
    parsed.password !== ""
  ) {
    throw new Error(`refused unsafe or non-plain MCP endpoint URL: ${rawUrl}`);
  }
  return rawUrl;
}
