import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createConnection } from "node:net";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { AcpExchange } from "../../../../verification/fixtures/acp-exchange.ts";
import { textField } from "../../../../verification/exact-json.ts";
import { z } from "../../../../verification/node_modules/zod/index.js";

const home = z.string().min(1).parse(process.env.HOME);
const marker = (name: string) => join(home, name);
function read(name: string): string {
  return z
    .string()
    .min(1)
    .parse(readFileSync(marker(name), "utf8").trim());
}
async function barrier(name: string): Promise<void> {
  if (!existsSync(marker(name))) return;
  const socket = createConnection(marker(name));
  await once(socket, "connect");
  socket.write("R");
  await once(socket, "data");
  socket.end();
}
function protobufField(tag: number, data: Buffer): Buffer {
  const length = data.length;
  const size = length < 128 ? [length] : [(length & 127) | 128, length >> 7];
  return Buffer.concat([Buffer.from([tag, ...size]), data]);
}
function step(session: string, action: string): string {
  const directory = marker(".gemini/antigravity-cli/conversations");
  mkdirSync(directory, { recursive: true });
  const file = join(directory, session + ".db");
  const banner =
    "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 1s.";
  if (action === "corrupt") {
    writeFileSync(file, "broken");
    return banner;
  }
  const db = new DatabaseSync(file);
  try {
    db.exec(
      "CREATE TABLE IF NOT EXISTS steps(idx INTEGER PRIMARY KEY,step_type INTEGER,status INTEGER,step_payload BLOB)",
    );
    const data = Buffer.from(
      JSON.stringify({
        error: {
          code: 429,
          status: "RESOURCE_EXHAUSTED",
          details: [
            {
              reason: "QUOTA_EXHAUSTED",
              metadata: { model: "gemini-4-neon-low", quotaResetDelay: "1s" },
            },
          ],
        },
      }),
    );
    const failure = action === "quota";
    const payload = failure
      ? Buffer.concat([Buffer.from([8, 17, 32, 3, 194]), protobufField(1, protobufField(26, data))])
      : Buffer.from([8, 15, 32, 3]);
    db.prepare("INSERT INTO steps(step_type,status,step_payload) VALUES (?,3,?)").run(
      failure ? 17 : 15,
      payload,
    );
    if (failure) writeFileSync(marker("quota"), "1");
    return failure || action === "quote" ? banner : read("principal");
  } finally {
    db.close();
  }
}
// Only this process holds the descendant witness socket. Its parent's exit
// cannot close it. The test also closes the socket on a failed assertion.
async function witnessDescendant(): Promise<void> {
  const witness = createConnection(marker("descendant.sock"));
  await once(witness, "connect");
  const pid = Buffer.alloc(4);
  pid.writeUInt32BE(process.pid);
  witness.write(pid);
  witness.resume();
  await once(witness, "close");
}

export async function runFixture(configuration: unknown): Promise<void> {
  if (process.argv[2] === "profile-descendant") return witnessDescendant();
  const options = z.object({ launchReceipt: z.string() }).nullish().parse(configuration);
  if (options) appendFileSync(options.launchReceipt, "started\n");
  assert.equal(process.env.AGY_CLI_FORCE_FILE_TOKEN_STORAGE, "1");
  assert.ok(process.env.PATH);
  for (const name of Object.keys(process.env)) {
    if (name !== "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
      assert.doesNotMatch(name, /^(GOOGLE|GEMINI|ANTIGRAVITY|GCLOUD|CLOUDSDK|AGY)_/);
  }
  const command = z.enum(["login", "usage", "acp"]).parse(process.argv[2]);
  if (command === "login") {
    if (process.argv[3] === "--status") {
      if (!existsSync(marker("principal"))) {
        process.exitCode = 1;
        return;
      }
      console.log("Signed in as " + read("principal") + " (Google OAuth)");
    } else {
      await barrier("login.sock");
      writeFileSync(marker("principal"), read("next"));
    }
    return;
  }
  if (command === "usage") {
    const remaining = z.coerce.number().min(0).max(1).parse(read("quota"));
    console.log(
      JSON.stringify({
        groups: [
          { buckets: [{ id: "gemini-weekly", window: "weekly", remaining_fraction: remaining }] },
        ],
      }),
    );
    return;
  }
  await runAcp();
}

async function runAcp(): Promise<void> {
  if (existsSync(marker("descendant.sock"))) {
    spawn(process.execPath, [process.argv[1], "profile-descendant"], { stdio: "ignore" });
  }
  // An idle child also supplies evidence of zero dispatches. Preserve earlier runs on restart.
  appendFileSync(marker("calls"), "");
  appendFileSync(marker("starts"), String(process.pid) + "\n");
  const agent = new AcpExchange();
  await agent.initialize("agy", {
    agentInfo: { name: "agy", version: "1.5.29" },
    agentCapabilities: { loadSession: true, sessionCapabilities: { resume: {}, close: {} } },
  });
  const prompts: Promise<void>[] = [];
  for (;;) {
    const req = await agent.readRequest();
    if (req === undefined) break;
    const method = z.string().parse(req.method);
    appendFileSync(marker("calls"), method + "\n");
    if (method === "session/new") {
      await barrier("before.sock");
      const count = read("calls")
        .split("\n")
        .filter((line) => line === "session/new").length;
      const sessionId =
        "019f0000-0000-7000-8000-" + read("prefix") + String(count).padStart(11, "0");
      const configuring = existsSync(marker("after.sock"));
      agent.respond(req, {
        sessionId,
        modes: {
          currentModeId: configuring ? "default" : "auto",
          availableModes: [
            { id: "default", name: "Default" },
            { id: "auto", name: "Auto" },
          ],
        },
      });
    } else if (method === "session/prompt") {
      const session = z
        .string()
        .uuid()
        .parse(textField(req, "params", "sessionId"));
      const action = existsSync(marker("action")) ? read("action") : "ok";
      prompts.push(
        barrier("prompt.sock").then(() => {
          if (action === "coded") {
            agent.send({
              jsonrpc: "2.0",
              id: req.id,
              error: { code: 429, message: "RESOURCE_EXHAUSTED" },
            });
          } else {
            agent.update(
              {
                sessionUpdate: "agent_message_chunk",
                content: { type: "text", text: step(session, action) },
              },
              session,
            );
            agent.endTurn(req);
          }
        }),
      );
    } else {
      await barrier("after.sock");
      agent.respond(req, {});
    }
  }
  await Promise.all(prompts);
  agent.close();
}
