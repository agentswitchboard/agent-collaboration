// The check after a run's turns. Claude's own transcripts say which tool servers the model was
// offered, which hooks ran and which instruction files were loaded. Transcripts can hold a session
// token, so only names and counts leave this file.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, sep } from "node:path";
import { z } from "zod";
import { isDebugRouterServer, isProductionServer, serverOfTool } from "./router-server-names.ts";

const SESSION_TOKEN = "sb_mcp_";
const nameSchema = z.union([z.string(), z.looseObject({ name: z.string() })]);
const namesSchema = z.array(nameSchema).default([]);
const attachmentSchema = z.looseObject({ type: z.string() });
const lineSchema = z.looseObject({
  type: z.string().optional(),
  attachment: attachmentSchema.optional(),
});
const answerSchema = z.looseObject({ message: z.looseObject({ model: z.string() }) });
/** Claude's own notices, such as a cancelled turn, carry this in place of a model. */
const NO_MODEL = "<synthetic>";
const toolsSchema = z.looseObject({
  addedNames: namesSchema,
  pendingMcpServers: namesSchema,
  needsAuthMcpServers: namesSchema,
  failedMcpServers: namesSchema,
});
const serversSchema = z.looseObject({ addedNames: namesSchema });
const promptSchema = z.looseObject({ tools: namesSchema });
const instructionsSchema = z.looseObject({ files: z.array(z.looseObject({ path: z.string() })) });

export interface TranscriptOffer {
  readonly transcripts: number;
  readonly servers: readonly string[];
  readonly mcpTools: number;
  readonly hooks: number;
  readonly instructionFiles: readonly string[];
  /** The models that answered, which can differ from the one the Session reports. */
  readonly answeringModels: readonly string[];
  readonly holdingSessionToken: number;
}

const spelled = (name: z.infer<typeof nameSchema>): string =>
  typeof name === "string" ? name : name.name;

/** Every transcript at any depth, so a subagent's is read too. */
function transcriptFiles(folder: string): string[] {
  if (!existsSync(folder)) return [];
  return readdirSync(folder, { recursive: true, encoding: "utf8" })
    .filter((path) => path.endsWith(".jsonl"))
    .sort()
    .map((path) => join(folder, path));
}

export function readTranscriptOffer(folder: string): TranscriptOffer {
  const servers = new Set<string>();
  const tools = new Set<string>();
  const instructionFiles = new Set<string>();
  const answeringModels = new Set<string>();
  let hooks = 0;
  let holdingSessionToken = 0;
  const files = transcriptFiles(folder);
  const addTools = (names: z.infer<typeof namesSchema>): void => {
    for (const name of names.map(spelled)) {
      const server = serverOfTool(name);
      if (server === null) continue;
      tools.add(name);
      servers.add(server);
    }
  };
  for (const file of files) {
    const text = readFileSync(file, "utf8");
    if (text.includes(SESSION_TOKEN)) holdingSessionToken += 1;
    for (const line of text.split("\n")) {
      if (line === "") continue;
      const value: unknown = JSON.parse(line);
      const { type, attachment } = lineSchema.parse(value);
      if (type === "assistant") answeringModels.add(answerSchema.parse(value).message.model);
      if (attachment === undefined) continue;
      if (attachment.type.startsWith("hook_")) hooks += 1;
      switch (attachment.type) {
        case "deferred_tools_delta": {
          const offer = toolsSchema.parse(attachment);
          addTools(offer.addedNames);
          for (const name of [
            ...offer.pendingMcpServers,
            ...offer.needsAuthMcpServers,
            ...offer.failedMcpServers,
          ])
            servers.add(spelled(name));
          break;
        }
        case "mcp_instructions_delta":
          for (const name of serversSchema.parse(attachment).addedNames) servers.add(spelled(name));
          break;
        case "prompt_snapshot":
          addTools(promptSchema.parse(attachment).tools);
          break;
        case "instructions":
          for (const { path } of instructionsSchema.parse(attachment).files)
            instructionFiles.add(path);
          break;
        default:
      }
    }
  }
  return {
    transcripts: files.length,
    servers: [...servers].sort(),
    mcpTools: tools.size,
    hooks,
    instructionFiles: [...instructionFiles].sort(),
    answeringModels: [...answeringModels].filter((model) => model !== NO_MODEL).sort(),
    holdingSessionToken,
  };
}

/** Why a run that may only use one model family was answered by another. */
export function answeringModelProblems(offer: TranscriptOffer, allowedPrefix: string): string[] {
  return offer.answeringModels
    .filter((model) => !model.startsWith(allowedPrefix))
    .map((model) => `was answered by ${model}, not the declared ${allowedPrefix}*`);
}

/** Why the Claude that ran was not isolated; an unread or empty folder is a problem too. */
export function transcriptProblems(offer: TranscriptOffer, runDirectory: string): string[] {
  const foreign = offer.servers.filter((name) => !isDebugRouterServer(name));
  return [
    ...foreign.map((name) =>
      isProductionServer(name, null)
        ? `was offered the production Router: ${name}`
        : `was offered a tool server that is not the debug Router's: ${name}`,
    ),
    ...(offer.hooks === 0 ? [] : [`ran hooks: ${offer.hooks}`]),
    ...offer.instructionFiles
      .filter((path) => !path.startsWith(runDirectory + sep))
      .map((path) => `loaded an instruction file from outside the run: ${path}`),
    ...(offer.servers.some(isDebugRouterServer)
      ? []
      : ["shows no debug Router tools, so its transcripts decide nothing"]),
  ];
}
