// Keep only protocol history and the presence of fixture configuration. Never log credentials.
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { watch } from "node:fs/promises";
import { setImmediate } from "node:timers/promises";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

const entry = process.argv[1];
if (!entry) throw new Error("fixture path unavailable");
const root = dirname(entry);
const geminiFolder = process.argv.indexOf("--gemini-dir");
const account = process.env.CLAUDE_CONFIG_DIR ??
  (geminiFolder < 0 ? undefined : process.argv[geminiFolder + 1]);
const managed = Boolean(account);
const home = account ?? join(process.env.HOME ?? "", ".claude");
if (!home.startsWith(root + "/")) throw new Error("home outside fixture");
const history = join(home, "history");
const sessionId = managed ? "managed-history" : "older-history";
const proxy = process.env.ANTHROPIC_BASE_URL === "http://127.0.0.1:9/anthropic" &&
  process.env.ANTHROPIC_AUTH_TOKEN === "proxy-canary";
const proxyAbsent = !process.env.ANTHROPIC_BASE_URL && !process.env.ANTHROPIC_AUTH_TOKEN;
appendFileSync(join(root, "launches"), JSON.stringify({ home, managed, proxy, proxyAbsent }) + "\n");
writeFileSync(join(root, "last-program"), String(process.pid));
mkdirSync(home, { recursive: true });
const settings = { configOptions: [{
  id: "mode", name: "Mode", category: "mode", type: "select", currentValue: "default",
  options: [{ value: "default", name: "Default" }, { value: "plan", name: "Plan" }],
}] };
const send = (value: unknown): void => { process.stdout.write(JSON.stringify(value) + "\n"); };
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) continue;
  const answer = (result:unknown):void => send({ jsonrpc: "2.0", id, result });
  const error = (code:number, message:string):void => send({ jsonrpc: "2.0", id, error: { code, message } });
  if (managed && ["session/new", "session/load", "session/prompt"].includes(method) &&
      existsSync(join(root, "refused-login"))) {
    if (existsSync(join(root, "hold-refusal"))) {
      writeFileSync(join(root, "refusal-started"), "");
      while (!existsSync(join(root, "release-refusal"))) await setImmediate();
    }
    error(-32000, "private-provider-text");
    continue;
  }
  if (method === "initialize") {
    if (!managed && existsSync(join(root, "hold-start"))) {
      const events = watch(root);
      writeFileSync(join(root, "starting"), "");
      for await (const event of events) {
        if (event.filename === "release" || existsSync(join(root, "release"))) break;
      }
    }
    if (existsSync(join(root, "never-ready"))) {
      writeFileSync(join(root, "waits-forever"), "");
      continue;
    }
    if (!managed && existsSync(join(root, "refuse-start"))) {
      error(-32603, "Claude fixture configuration is invalid");
      continue;
    }
    answer({ protocolVersion: 1, agentCapabilities: { loadSession: true }, agentInfo: { name: "history", version: "1" } });
  } else if (method === "session/new") {
    // A held create keeps its session at once. Others are kept from their first turn on.
    const held = existsSync(join(root, "hold-create"));
    if (held) {
      writeFileSync(join(root, "create-held"), "");
      while (existsSync(join(root, "hold-create"))) await setImmediate();
    }
    writeFileSync(history, held ? sessionId + "\n" : "");
    answer({ sessionId, ...settings });
  } else if (method === "session/load") {
    if (!existsSync(history) || !readFileSync(history, "utf8").split("\n").includes(params.sessionId)) {
      error(-32002, "Session not found");
    } else {
      answer(settings);
    }
  } else if (method === "session/set_config_option") {
    settings.configOptions[0].currentValue = params.value;
    answer(settings);
  } else if (method === "session/prompt") {
    if (!managed && existsSync(join(root, "exit-on-prompt"))) {
      writeFileSync(join(root, "exited"), "");
      process.exit(1);
    }
    if (existsSync(join(root, "hold-turn"))) {
      writeFileSync(join(root, "turn-held"), "");
      while (existsSync(join(root, "hold-turn"))) await setImmediate();
    }
    appendFileSync(history, params.sessionId + "\n");
    appendFileSync(join(home, "turns"), params.sessionId + "\n");
    answer({ stopReason: "end_turn" });
  } else if (method === "session/set_mode" || method === "session/close") {
    answer({});
  } else {
    error(-32601, "Unknown method");
  }
}
