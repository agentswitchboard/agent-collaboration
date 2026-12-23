import { existsSync, watch, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

export async function runFixture(receipt: string): Promise<void> {
  const args = process.argv.slice(2);
  if (args[0] === "usage" || args[0] === "status") {
    const { HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, NO_OPEN_BROWSER } = process.env;
    const allowed = ["HOME", "PATH", "LANG", "LC_ALL", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "NO_OPEN_BROWSER"];
    // Core Foundation injects this even when Node starts with an empty environment.
    if (process.platform === "darwin") allowed.push("__CF_USER_TEXT_ENCODING");
    if (!HOME || HOME !== process.cwd() || XDG_CONFIG_HOME !== HOME + "/xdg-config"
      || XDG_DATA_HOME !== HOME + "/xdg-data"
      || Object.keys(process.env).some((name) => !allowed.includes(name))) {
      process.exitCode = 5;
      return;
    }
    if (args[0] === "usage") {
      if (args[1] !== "--json" || args[2] !== "--leader-socket" || !args[3]?.endsWith(".sock")) {
        process.exitCode = 6;
        return;
      }
      process.stdout.write(JSON.stringify({
        status: "authenticated", isAuthenticated: true, userId: "fixture", weekly: { used_percent: 10 },
      }));
      return;
    }
    if (args.join(" ") !== "status --format json" || NO_OPEN_BROWSER !== "1") {
      process.exitCode = 7;
      return;
    }
    process.stdout.write(JSON.stringify({ status: "authenticated", isAuthenticated: true, userId: "fixture" }));
    return;
  }
  const { HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, NO_OPEN_BROWSER, PATH } = process.env;
  writeFileSync(receipt, JSON.stringify({
    args, HOME, XDG_CONFIG_HOME, XDG_DATA_HOME, NO_OPEN_BROWSER, PATH,
    leaked: "CURSOR_API_KEY" in process.env || "OPENAI_API_KEY" in process.env,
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
    const result = request.method === "initialize"
      ? { protocolVersion: 1, agentCapabilities: {}, authMethods: [{ id: "cursor_login", name: "Cursor login" }] }
      : {};
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }) + "\n");
  }
}
