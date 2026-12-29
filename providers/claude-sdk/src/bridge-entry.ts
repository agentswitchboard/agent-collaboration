import { createInterface } from "node:readline";
import { readFile } from "node:fs/promises";
import { z } from "zod";
import { answer, openSession, sessions } from "./live-session.ts";
import { send, notify, request, envelope, Refusal, type Request, type Sdk } from "./wire-schema.ts";
for (const key of ["log", "info", "warn", "debug"] as const) console[key] = console.error;
const sdkFileUrl = z.url({ protocol: /^file$/ }).parse(process.argv[1]);
const sdk: Sdk = await import(sdkFileUrl);
const required = [
  "query",
  "resolveSettings",
  "filterEscalatingDefaultMode",
  "forkSession",
  "renameSession",
  "deleteSession",
  "getSessionMessages",
] as const;
if (required.some((name) => typeof sdk[name] !== "function"))
  throw new Error("Incomplete Claude Agent SDK");
const pkg = z
  .object({ version: z.string() })
  .parse(JSON.parse(await readFile(new URL("package.json", sdkFileUrl), "utf8")));
const ephemeral = new Map<string, AbortController>();
async function side(
  p: Extract<Request, { method: "session/side_question" }>["params"],
): Promise<object> {
  const dir = p.cwd;
  const { sessionId } = await sdk.forkSession(p.parentSessionId, { dir });
  const identity = { sessionId, parentSessionId: p.parentSessionId };
  notify("ephemeral_fork_created", identity);
  const abortController = new AbortController();
  ephemeral.set(sessionId, abortController);

  try {
    const query = sdk.query({
      prompt: p.question,
      options: {
        cwd: dir,
        resume: sessionId,
        pathToClaudeCodeExecutable:
          p.pathToClaudeCodeExecutable ?? process.env.CLAUDE_CODE_EXECUTABLE,
        abortController,
        permissionMode: "plan",
        permissionPrompts: "none",
        persistSession: false,
        mcpServers: {},
        strictMcpConfig: true,
        maxTurns: 1,
      },
    });
    try {
      for await (const event of query)
        if (event.type === "result" && event.subtype === "success")
          return { answer: event.result, isError: event.is_error };
    } finally {
      query.close();
    }
    return { answer: "", isError: true, refusalReason: "no_result" };
  } catch {
    return {
      answer: "",
      isError: true,
      refusalReason: abortController.signal.aborted ? "cancelled" : "query_failed",
    };
  } finally {
    ephemeral.delete(sessionId);
    await sdk.deleteSession(sessionId, { dir });
    notify("ephemeral_fork_deleted", identity);
  }
}
async function dispatch(r: Request, id: string): Promise<unknown> {
  switch (r.method) {
    case "initialize":
      return {
        sdkVersion: pkg.version,
        nodeVersion: process.versions.node,
        claudeCodeVersion: process.env.CLAUDE_CODE_VERSION ?? null,
        capabilities: required,
      };
    case "session/open":
      return openSession(sdk, r.params, id);
    case "session/approval_response":
      return answer(r.params);
    case "session/fork":
      return sdk.forkSession(r.params.parentSessionId, {
        dir: r.params.cwd,
        upToMessageId: r.params.upToMessageId,
      });
    case "session/side_question":
      return side(r.params);
    case "session/delete":
      await sdk.deleteSession(r.params.sessionId, { dir: r.params.cwd });
      return { deleted: true };
    case "session/rename":
      await sdk.renameSession(r.params.sessionId, r.params.title, { dir: r.params.cwd });
      return { renamed: true };
  }
  if (r.method === "session/interrupt" && ephemeral.has(r.params.sessionId)) {
    ephemeral.get(r.params.sessionId)?.abort();
    return { stillQueued: [], cancelled: [] };
  }
  const session = sessions.get(r.params.sessionId);
  if (!session || session.opening) throw new Refusal("not_open");
  switch (r.method) {
    case "session/prompt":
    case "session/steer":
      return session.input(r);
    case "session/close":
      session.close();
      return { closed: true };
    case "session/set_setting":
      return session.settings(r.params);
    case "session/rewind":
      return session.query.rewindFiles(r.params.userMessageId, { dryRun: r.params.dryRun });
    case "session/interrupt": {
      const receipt = await session.query.interrupt();
      if (!receipt) throw new Refusal("no_interrupt_receipt");
      return { stillQueued: receipt.still_queued, cancelled: receipt.cancelled ?? [] };
    }
  }
}
async function handle(line: string): Promise<void> {
  let id: string | null = null;
  try {
    const data: unknown = JSON.parse(line);
    id = envelope.parse(data).id;
    const result = await dispatch(request.parse(data), id);
    send({ type: "response", id, ok: true, result });
  } catch (error) {
    const code =
      error instanceof Refusal
        ? error.message
        : error instanceof SyntaxError || error instanceof z.ZodError
          ? "invalid_frame"
          : "sdk_failure";
    send({ type: "response", id, ok: false, error: { code, message: code } });
  }
}
const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
for await (const line of lines) void handle(line);
for (const session of sessions.values()) session.close();
