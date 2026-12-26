// Sessions live in the account's own folder, so a session is found again only under its account.
// Keep session names only. Never log credentials or the environment.
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout } from "node:timers/promises";

const geminiFolder = process.argv.indexOf("--gemini-dir");
const folder = process.env.CLAUDE_CONFIG_DIR ??
  (geminiFolder < 0 ? undefined : process.argv[geminiFolder + 1]);
if (!folder?.startsWith("/")) throw new Error("not a managed start");
mkdirSync(folder, { recursive: true });
const sessions = join(folder, "sessions");
appendFileSync(join(folder, "starts"), `${process.pid}\n`);
const failing = join(folder, "failing-starts");
if (existsSync(failing)) {
  const left = Number(readFileSync(failing, "utf8"));
  if (left > 0) {
    writeFileSync(failing, String(left - 1));
    process.exit(3);
  }
}
const saved = (): string[] =>
  existsSync(sessions) ? readFileSync(sessions, "utf8").trimEnd().split("\n") : [];
const settings = { configOptions: [{
  id: "mode", name: "Mode", category: "mode", type: "select", currentValue: "default",
  options: [{ value: "default", name: "Default" }, { value: "plan", name: "Plan" }],
}] };
const send = (value: unknown): void => { process.stdout.write(JSON.stringify(value) + "\n"); };
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue;
  const answer = (result: unknown): void => send({ jsonrpc: "2.0", id, result });
  const refuse = (code: number, message: string): void =>
    send({ jsonrpc: "2.0", id, error: { code, message } });
  if (method === "initialize") {
    // The program runs and is not ready until the test removes this file.
    const held = join(folder, "hold-start");
    if (existsSync(held)) writeFileSync(join(folder, "start-held"), "");
    while (existsSync(held)) await setTimeout(10);
    answer({ protocolVersion: 1, agentCapabilities: { loadSession: true }, agentInfo: { name: "sessions", version: "1" } });
  } else if (method === "session/new" && existsSync(join(folder, "hold-create"))) {
    // Never answered: the test ends this process while the create waits.
    writeFileSync(join(folder, "create-held"), "");
  } else if (method === "session/new") {
    const sessionId = `account-session-${process.pid}-${saved().length}`;
    appendFileSync(sessions, sessionId + "\n");
    answer({ sessionId, ...settings });
  } else if (method === "session/load") {
    if (saved().includes(params.sessionId)) answer(settings);
    else refuse(-32002, "Session not found");
  } else if (method === "session/set_config_option") {
    answer(settings);
  } else if (method === "session/prompt") {
    appendFileSync(join(folder, "turns"), params.sessionId + "\n");
    answer({ stopReason: "end_turn" });
  } else if (method === "session/set_mode" || method === "session/close") {
    answer({});
  } else {
    refuse(-32601, "Unknown method");
  }
}
