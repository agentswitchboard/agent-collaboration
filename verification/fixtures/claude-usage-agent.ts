import { z } from "zod";
import { AcpExchange } from "./acp-exchange.ts";

/**
 * A Claude ACP stand-in whose every prompt reports a rejected five-hour rate
 * limit the way the Claude ACP adapter forwards it: a `usage_update` carrying
 * `_meta["_claude/rateLimit"]`. It serves any number of sessions until stdin ends.
 */
export async function runFixture(configuration: unknown): Promise<void> {
  const { resetsAt } = z.object({ resetsAt: z.number().int() }).parse(configuration);
  const agent = new AcpExchange();
  await agent.initialize("claude-usage-fixture", { agentCapabilities: { loadSession: true } });
  let sessions = 0;
  for (;;) {
    const request = await agent.readRequest();
    if (request === undefined) return;
    if (!("id" in request)) continue;
    if (request.method === "session/new") {
      sessions += 1;
      agent.respond(request, {
        sessionId: `usage-session-${sessions}`,
        modes: { currentModeId: "default", availableModes: [{ id: "default", name: "Default" }] },
      });
    } else if (request.method === "session/prompt") {
      const { sessionId } = z
        .object({ params: z.object({ sessionId: z.string() }) })
        .parse(request).params;
      agent.update(
        {
          sessionUpdate: "usage_update",
          used: 1,
          size: 200000,
          _meta: {
            "_claude/rateLimit": { status: "rejected", rateLimitType: "five_hour", resetsAt },
          },
        },
        sessionId,
      );
      agent.endTurn(request);
    } else {
      agent.respond(request, {});
    }
  }
}
