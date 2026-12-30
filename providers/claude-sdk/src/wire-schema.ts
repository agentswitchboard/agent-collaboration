import { z } from "zod";
import type { Options } from "../../../verification/node_modules/@anthropic-ai/claude-agent-sdk/sdk.js";
export type Sdk =
  typeof import("../../../verification/node_modules/@anthropic-ai/claude-agent-sdk/sdk.js");
const text = z.string().min(1);
const mode = z.enum(["default", "plan", "acceptEdits", "dontAsk", "auto", "bypassPermissions"]);
export const effort = z.enum(["default", "low", "medium", "high", "xhigh", "max"]);
const object = z.record(z.string(), z.unknown());
const session = z.object({ sessionId: text });
const saved = session.extend({ cwd: text });
const fork = z.object({ parentSessionId: text, cwd: text, upToMessageId: text.optional() });
const server = z.union([
  z.object({
    type: z.literal("stdio").optional(),
    command: text,
    args: z.array(z.string()).optional(),
    env: z.record(text, z.string()).optional(),
  }),
  z.object({
    type: z.enum(["http", "sse"]),
    url: text,
    headers: z.record(text, z.string()).optional(),
  }),
]);
const open = z.object({
  kind: z.enum(["create", "load", "resume"]),
  cwd: text,
  sessionId: text.optional(),
  model: text.optional(),
  permissionMode: mode.optional(),
  effort: effort.optional(),
  fast: z.boolean().optional(),
  additionalDirectories: z.array(text).default([]),
  allowDangerouslySkipPermissions: z.boolean().default(false),
  plugins: z.array(z.object({ type: z.literal("local"), path: text })).default([]),
  mcpServers: z.record(text, server).default({}),
  deniedMcpServers: z
    .array(
      z.union([text.transform((serverName) => ({ serverName })), z.object({ serverName: text })]),
    )
    .default([]),
  sandbox: z.custom<Options["sandbox"]>((v) => object.safeParse(v).success).optional(),
  outputFormat: z.object({ type: z.literal("json_schema"), schema: object }).optional(),
  pathToClaudeCodeExecutable: text.optional(),
});
export type Open = z.infer<typeof open>;
const input = session.extend({
  messageUuid: z.uuidv7(),
  contentBlocks: z
    .array(
      z.discriminatedUnion("type", [
        z.object({ type: z.literal("text"), text: z.string() }),
        z.object({
          type: z.literal("image"),
          source: z.object({
            type: z.literal("base64"),
            media_type: z.enum(["image/png", "image/jpeg", "image/webp", "image/gif"]),
            data: text,
          }),
        }),
        z.object({
          type: z.literal("document"),
          source: z.object({
            type: z.literal("base64"),
            media_type: z.literal("application/pdf"),
            data: text,
          }),
        }),
      ]),
    )
    .min(1),
  clientComposed: z.boolean().optional(),
  isCompaction: z.boolean().optional(),
  allowStartWhenIdle: z.boolean().optional(),
});
const setting = session.extend({
  kind: z.enum(["mode", "model", "fast", "effort"]),
  value: z.union([text, z.boolean()]),
  allowDangerouslySkipPermissions: z.boolean().default(false),
});
export type Setting = z.infer<typeof setting>;
export const permissionMode = mode;
const destination = z.enum([
  "userSettings",
  "projectSettings",
  "localSettings",
  "session",
  "cliArg",
]);
const update = z.union([
  z.object({
    type: z.enum(["addRules", "replaceRules", "removeRules"]),
    rules: z.array(z.object({ toolName: text, ruleContent: text.optional() })),
    behavior: z.enum(["ask", "allow", "deny"]),
    destination,
  }),
  z.object({
    type: z.enum(["addDirectories", "removeDirectories"]),
    directories: z.array(text),
    destination,
  }),
  z.object({ type: z.literal("setMode"), mode: mode.exclude(["bypassPermissions"]), destination }),
]);
const decision = z.discriminatedUnion("behavior", [
  z.object({ behavior: z.literal("deny"), message: text, interrupt: z.boolean().optional() }),
  z.object({
    behavior: z.literal("allow"),
    updatedInput: object.optional(),
    updatedPermissions: z.array(update).optional(),
  }),
]);
function rpc<M extends string, P extends z.ZodType>(
  method: M,
  params: P,
): z.ZodObject<{ method: z.ZodLiteral<M>; params: P }> {
  return z.object({ method: z.literal(method), params });
}
export const envelope = z.object({ type: z.literal("request"), id: z.uuidv7() });
export const request = z.discriminatedUnion("method", [
  rpc("initialize", z.object({})),
  rpc("session/open", open),
  rpc("session/prompt", input),
  rpc("session/steer", input),
  rpc("session/set_setting", setting),
  rpc("session/close", session),
  rpc("session/interrupt", session.extend({ cancelQueued: z.boolean().default(false) })),
  rpc("session/fork", fork),
  rpc("session/delete", saved.partial({ cwd: true })),
  rpc("session/rename", saved.extend({ title: text })),
  rpc("session/rewind", session.extend({ userMessageId: text, dryRun: z.boolean() })),
  rpc(
    "session/side_question",
    fork.extend({
      question: text,
      timeoutMs: z.number().int().positive(),
      pathToClaudeCodeExecutable: text.optional(),
    }),
  ),
  rpc("session/approval_response", z.object({ requestId: text, decision })),
]);
export type Request = z.infer<typeof request>;
export function send(frame: unknown): void {
  process.stdout.write(JSON.stringify(frame) + "\n");
}
export function notify(method: string, params: object): void {
  send({ type: "notification", method: "session/" + method, params });
}
export function notifyConversationReset(params: {
  sessionId: string;
  newSessionId: string;
  trigger: string;
}): void {
  notify("conversation_reset", params);
}
export class Refusal extends Error {}
