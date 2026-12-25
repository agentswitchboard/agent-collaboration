// Tells the production Router's tool servers from the debug Router's.

/** The names under which the owner's settings reach the production Router. */
const PRODUCTION_NAME = "agent-router";
/** The production Router's own ports, whatever a server is called. */
const PRODUCTION_PORTS = [":19741", ":19742", ":19743"] as const;
const DEBUG_ROUTER_SERVERS: ReadonlySet<string> = new Set([
  "router-session",
  "router-coordination",
  "router-workspace",
]);

export function isProductionServer(name: string, urlHost: string | null): boolean {
  return (
    name.startsWith(PRODUCTION_NAME) ||
    (urlHost !== null && PRODUCTION_PORTS.some((port) => urlHost.endsWith(port)))
  );
}

export const isDebugRouterServer = (name: string): boolean => DEBUG_ROUTER_SERVERS.has(name);

/** The server in a tool name such as `mcp__router-session__endpoints_list`; null for any other. */
export function serverOfTool(tool: string): string | null {
  return /^mcp__(.+?)__/.exec(tool)?.[1] ?? null;
}
