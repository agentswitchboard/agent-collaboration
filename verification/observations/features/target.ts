import { isAbsolute } from "node:path";
import { z } from "zod";

const absolutePath = z.string().refine(isAbsolute, "absolute path required");

/** Settings that a person would pick: a cheap model, and the mode the check needs. */
const startSettingsSchema = z.strictObject({
  mode: z.string().min(1).optional(),
  model: z.string().min(1).optional(),
  effort: z.string().min(1).optional(),
});
export type StartSettings = z.infer<typeof startSettingsSchema>;

const questionToolSchema = z.strictObject({
  server: z.string().min(1),
  tool: z.string().min(1),
  choice: z.string().min(1),
});

const programSchema = z.strictObject({
  name: z.string().min(1),
  endpoint: z.string().min(1),
  /** Works without asking anybody. */
  auto: startSettingsSchema,
  /** Asks before it runs a command; absent when the program has no such mode. */
  asking: startSettingsSchema.optional(),
  /** A person-required MCP question tool on this target, such as preview-person-question. */
  questionTool: questionToolSchema.optional(),
});
export type AgentProgram = z.infer<typeof programSchema>;

export const callerHarnessSchema = z.enum(["claude", "codex", "cursor", "antigravity"]);
export type CallerHarness = z.infer<typeof callerHarnessSchema>;

export const targetSchema = z.strictObject({
  /** For the report only, such as "preview", "staging" or "production". */
  name: z.string().min(1),
  /** The `agent-collaboration` of the Router under test. */
  cli: absolutePath,
  /** Which Router; absent means the installed one. */
  serviceDirectory: absolutePath.optional(),
  /**
   * The admitted chat that starts the sessions and gets their messages. Absent means the chat this
   * runs in; a staging or preview Router has a chat of its own.
   */
  callerSessionId: z.string().min(1).optional(),
  /**
   * The harness endpoint admitted for `callerSessionId`, matching `codex-router session admit --harness`.
   */
  callerHarness: callerHarnessSchema.optional(),
  workspaceId: z.string().min(1),
  /** The board area for this run's one thread, which is resolved at the end. */
  areaId: z.string().min(1),
  /** An existing, trusted folder on this Mac where the sessions may write. */
  folder: absolutePath,
  programs: z.array(programSchema).min(1),
  otherMac: z
    .strictObject({
      machineId: z.string().min(1),
      label: z.string().min(1),
      folder: absolutePath,
    })
    .optional(),
});
export type Target = z.infer<typeof targetSchema>;
