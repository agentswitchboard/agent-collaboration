import { appendFileSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { z } from "zod";
import { AcpExchange } from "./acp-exchange.ts";
import { fileAppears, startReleaseBarrier } from "./release-barrier.ts";

/**
 * A Claude ACP stand-in whose every prompt reports a rejected five-hour rate
 * limit the way the Claude ACP adapter forwards it: a `usage_update` carrying
 * `_meta["_claude/rateLimit"]`. It serves any number of sessions until stdin ends.
 *
 * Every start appends its process id to `starts` in its configuration directory,
 * and session ids name the start that made them, so a restarted worker is visible
 * and never reuses an earlier id.
 *
 * Each worker runs under one profile's `CLAUDE_CONFIG_DIR`: its session ids carry
 * that profile's directory name, and every turn appends its session id to
 * `turns`, and its session id and prompt text to `prompts` (one JSON line each),
 * inside that directory, so a test can see which profile ran each turn and what
 * the session was told.
 *
 * With `holdLoad` it notes each load in that file, answers it once
 * `<holdLoad>.release` exists, and reports no limit.
 */
export async function runFixture(configuration: unknown): Promise<void> {
  const { resetsAt, holdReport, holdLoad } = z
    .object({
      resetsAt: z.number().int(),
      holdReport: z.string().min(1).optional(),
      holdLoad: z.string().min(1).optional(),
    })
    .parse(configuration);
  if (holdReport !== undefined) startReleaseBarrier(holdReport);
  if (holdLoad !== undefined) startReleaseBarrier(holdLoad);
  const configDirectory = process.env.CLAUDE_CONFIG_DIR;
  const worker = configDirectory === undefined ? "ambient" : basename(dirname(configDirectory));
  let start = 1;
  if (configDirectory !== undefined) {
    const starts = join(configDirectory, "starts");
    appendFileSync(starts, `${process.pid}\n`);
    start = readFileSync(starts, "utf8").trim().split("\n").length;
  }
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
        sessionId: `${worker}-start-${start}-session-${sessions}`,
        modes: { currentModeId: "default", availableModes: [{ id: "default", name: "Default" }] },
      });
    } else if (request.method === "session/load" && holdLoad !== undefined) {
      appendFileSync(holdLoad, "load\n");
      await fileAppears(`${holdLoad}.release`);
      agent.respond(request, {});
    } else if (request.method === "session/prompt") {
      const { sessionId, prompt } = z
        .object({
          params: z.object({
            sessionId: z.string(),
            prompt: z.array(z.object({ text: z.string().optional() })),
          }),
        })
        .parse(request).params;
      if (configDirectory !== undefined) {
        const text = prompt.map((block) => block.text ?? "").join("");
        appendFileSync(
          join(configDirectory, "prompts"),
          `${JSON.stringify({ sessionId, text })}\n`,
        );
        appendFileSync(join(configDirectory, "turns"), `${sessionId}\n`);
      }
      if (holdReport !== undefined) {
        const released = fileAppears(`${holdReport}.release`);
        agent.receipt(holdReport, { sessionId });
        await released;
      }
      if (holdLoad !== undefined) {
        agent.endTurn(request);
        continue;
      }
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
