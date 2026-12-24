import { existsSync, watch, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

export async function runFixture(receipt: string): Promise<void> {
  const args = process.argv.slice(2);
  if (args[0] === "usage" || args[0] === "status") {
    // Adapter-only tests still drive these probes. Host startup must not.
    writeFileSync(`${receipt}.probe`, args[0]);
    const { HOME, GROK_HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, NO_OPEN_BROWSER } = process.env;
    const profile = process.cwd();
    if (!HOME || HOME === profile || "CODEX_ROUTER_TOKEN" in process.env) {
      process.exitCode = 5;
      return;
    }
    if (args[0] === "usage") {
      if (
        GROK_HOME !== profile || "XAI_API_KEY" in process.env ||
        args[1] !== "--json" || args[2] !== "--leader-socket" || !args[3]?.endsWith(".sock")
      ) {
        process.exitCode = 6;
        return;
      }
      process.stdout.write(JSON.stringify({
        status: "authenticated", isAuthenticated: true, userId: "fixture", weekly: { used_percent: 10 },
      }));
      return;
    }
    if (
      XDG_CONFIG_HOME !== `${profile}/xdg-config` || XDG_DATA_HOME !== `${profile}/xdg-data` ||
      "CURSOR_API_KEY" in process.env || args.join(" ") !== "status --format json" ||
      NO_OPEN_BROWSER !== "1"
    ) {
      process.exitCode = 7;
      return;
    }
    process.stdout.write(JSON.stringify({ status: "authenticated", isAuthenticated: true, userId: "fixture" }));
    return;
  }
  const { HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, NO_OPEN_BROWSER, PATH } = process.env;
  writeFileSync(receipt, JSON.stringify({
    args, HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, NO_OPEN_BROWSER, PATH,
    configuredKey: process.env.CURSOR_API_KEY === "fixture",
  }));
  if (args.includes("fail")) {
    process.exitCode = 4;
    return;
  }
  if (args.includes("enabled")) {
    const doorbell = `${receipt}.doorbell`;
    writeFileSync(doorbell, "");
    watch(doorbell, { persistent: false }, (): void => {
      if (existsSync(`${receipt}.retire`)) process.exit(0);
    });
  }
  for await (const line of createInterface({ input: process.stdin })) {
    const request: unknown = JSON.parse(line);
    if (typeof request !== "object" || request === null || !("id" in request) || !("method" in request)) continue;
    if (request.method === "authenticate") {
      if (
        !("params" in request) || typeof request.params !== "object" || request.params === null ||
        !("methodId" in request.params) || request.params.methodId !== "cursor_login"
      ) {
        process.exitCode = 8;
        return;
      }
      writeFileSync(`${receipt}.authenticated`, "cursor_login");
    }
    const result = request.method === "initialize"
      ? { protocolVersion: 1, agentCapabilities: {}, authMethods: [{ id: "cursor_login", name: "Cursor login" }] }
      : {};
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }) + "\n");
  }
}
