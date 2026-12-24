// A scripted `agy` for rehearsing Route A without a sign-in. Name this file as the plan's
// `antigravity.executable`. It answers the Router's two probes and, over ACP, does what the
// recorded agent did: every load returns the Session to Neon with high effort, and a second prompt
// joins the running turn while the first request ends at once. A run on it proves the route and
// the Router's half; it is never evidence about Antigravity.
import { z } from "zod";
import { AcpExchange } from "../../../fixtures/acp-exchange.ts";
import { requestParameters } from "../../../fixtures/acp-stdio.ts";
import { newOperationId } from "../transport/journey-requests.ts";
import { StreamingMcpClient } from "../transport/streaming-mcp-client.ts";

type Request = Record<string, unknown>;
const DEFAULTS = { model: "gemini-4-neon", thought_level: "high", mode: "default" };
const CHOICES: Readonly<Record<keyof typeof DEFAULTS, readonly string[]>> = {
  model: ["gemini-4-neon", "gemini-4-hydrogen"],
  thought_level: ["low", "medium", "high", "xhigh"],
  mode: ["default", "accept-edits", "auto", "plan"],
};
const settingSchema = z.enum(["model", "thought_level", "mode"]);
const promptSchema = z.object({ prompt: z.array(z.object({ text: z.string().optional() })) });
const serversSchema = z.object({
  mcpServers: z.array(
    z.object({
      name: z.string(),
      url: z.string().optional(),
      headers: z.array(z.object({ name: z.string(), value: z.string() })).optional(),
    }),
  ),
});

interface Session {
  settings: typeof DEFAULTS;
  servers: z.infer<typeof serversSchema>["mcpServers"];
  /** The prompt whose command is still running, waiting for a steer. */
  running: { request: Request; text: string; tool: string } | null;
}

class ScriptedAntigravity {
  private readonly acp = new AcpExchange();
  private readonly sessions = new Map<string, Session>();
  private tools = 0;

  async serve(): Promise<void> {
    await this.acp.initialize("Scripted Antigravity", {
      agentCapabilities: {
        loadSession: true,
        mcpCapabilities: { http: true },
        promptCapabilities: { image: true, audio: false, embeddedContext: true },
        sessionCapabilities: { resume: {}, close: {}, load: {}, additionalDirectories: {} },
      },
    });
    for (;;) {
      const request = await this.acp.readRequest();
      if (request === undefined) return this.acp.close();
      if (request.method !== undefined) await this.answer(request);
    }
  }

  private async answer(request: Request): Promise<void> {
    switch (request.method) {
      case "session/new": {
        const id = newOperationId();
        const session = this.open(id, request);
        return this.acp.respond(request, { sessionId: id, ...advertised(session) });
      }
      case "session/load":
      case "session/resume":
        return this.acp.respond(request, advertised(this.open(sessionOf(request), request)));
      case "session/set_config_option": {
        const { configId, value } = z
          .object({ configId: settingSchema, value: z.string() })
          .parse(requestParameters(request));
        const session = this.session(request);
        session.settings[configId] = value;
        return this.acp.respond(request, advertised(session));
      }
      case "session/set_mode":
        this.session(request).settings.mode = z
          .object({ modeId: z.string() })
          .parse(requestParameters(request)).modeId;
        return this.acp.respond(request, {});
      case "session/prompt":
        return this.prompt(request);
      case "session/cancel": {
        const session = this.session(request);
        if (session.running !== null) this.acp.endTurn(session.running.request, "cancelled");
        session.running = null;
        return;
      }
      case "session/close":
        this.sessions.delete(sessionOf(request));
        return this.acp.respond(request, {});
      default:
        if (request.id !== undefined)
          this.acp.send({
            jsonrpc: "2.0",
            id: request.id,
            error: { code: -32601n, message: "Method not found" },
          });
    }
  }

  private open(id: string, request: Request): Session {
    const session: Session = {
      settings: { ...DEFAULTS },
      servers: serversSchema.parse(requestParameters(request)).mcpServers,
      running: null,
    };
    this.sessions.set(id, session);
    return session;
  }

  private session(request: Request): Session {
    const session = this.sessions.get(sessionOf(request));
    if (session === undefined) throw new Error("the request names a Session that is not open");
    return session;
  }

  private async prompt(request: Request): Promise<void> {
    const id = sessionOf(request);
    const session = this.session(request);
    const text = promptSchema
      .parse(requestParameters(request))
      .prompt.map((block) => block.text ?? "")
      .join("\n");
    if (session.running !== null) return this.steer(id, session, session.running, request, text);
    if (text.includes("sleep 8")) {
      session.running = { request, text, tool: this.startTool(id, "sleep 8") };
      return;
    }
    if (text.includes("endpoints_list")) {
      const tool = this.startTool(id, "MCP Tool endpoints_list");
      this.says(id, await routerServiceEpoch(session));
      this.finishTool(id, tool);
    } else this.says(id, "READY");
    this.acp.endTurn(request);
  }

  /** The first request ends before the tool does; the steer's request ends the combined work. */
  private steer(
    id: string,
    session: Session,
    running: NonNullable<Session["running"]>,
    request: Request,
    text: string,
  ): void {
    session.running = null;
    this.acp.endTurn(running.request);
    this.finishTool(id, running.tool);
    const [name] = running.text.match(/ORIGINAL-[0-9A-F]+/) ?? [];
    const lines = Array.from(
      { length: 20 },
      (_, index) => `${name}-${String(index + 1).padStart(2, "0")} is one line of the first answer`,
    );
    this.says(id, [...lines, text.match(/STEERED-[0-9A-F]+/)?.[0] ?? ""].join("\n"));
    this.acp.endTurn(request);
  }

  private startTool(id: string, title: string): string {
    this.tools += 1;
    const toolCallId = `scripted-tool-${this.tools}`;
    this.acp.update(
      { sessionUpdate: "tool_call", toolCallId, title, kind: "execute", status: "in_progress" },
      id,
    );
    return toolCallId;
  }

  private finishTool(id: string, toolCallId: string): void {
    this.acp.update({ sessionUpdate: "tool_call_update", toolCallId, status: "completed" }, id);
  }

  private says(id: string, text: string): void {
    this.acp.update({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } }, id);
  }
}

const sessionOf = (request: Request): string =>
  z.object({ sessionId: z.string() }).parse(requestParameters(request)).sessionId;

function advertised({ settings }: Session): Record<string, unknown> {
  return {
    configOptions: settingSchema.options.map((id) => ({
      id,
      name: id,
      category: id,
      type: "select",
      currentValue: settings[id],
      options: CHOICES[id].map((value) => ({ value, name: value })),
    })),
    modes: {
      currentModeId: settings.mode,
      availableModes: CHOICES.mode.map((id) => ({ id, name: id })),
    },
  };
}

/** Learns the epoch the only allowed way: a real call to the server the Router injected. */
async function routerServiceEpoch(session: Session): Promise<string> {
  const server = session.servers.find((candidate) => candidate.name === "router-session");
  if (server?.url === undefined) return "the Router offered no HTTP server";
  const bearer = server.headers
    ?.find((header) => header.name.toLowerCase() === "authorization")
    ?.value.replace(/^Bearer /, "");
  const client = new StreamingMcpClient(server.url, bearer);
  await client.initialize(5000);
  const listed = await client.callTool("endpoints_list", {}, { timeoutMs: 5000 });
  const epoch = z.looseObject({ serviceEpoch: z.string() });
  const answer = listed.kind === "answered" ? epoch.safeParse(listed.value) : undefined;
  return answer?.success === true ? answer.data.serviceEpoch : `endpoints_list was ${listed.kind}`;
}

const command = process.argv.slice(2);
if (command.join(" ") === "login --status")
  process.stdout.write("Signed in as scripted-agent@example.invalid (Google OAuth)\n");
else if (command.join(" ") === "usage --json")
  process.stdout.write(
    `${JSON.stringify({
      status: "SUCCESS",
      command: {
        name: "usage",
        data: {
          groups: [
            {
              buckets: [{ id: "gemini-5h", window: "5h", remaining_fraction: 1, reset_time: null }],
            },
          ],
        },
      },
    })}\n`,
  );
else if (command[0] === "acp") await new ScriptedAntigravity().serve();
else throw new Error("the scripted agent answers login --status, usage --json and acp");
