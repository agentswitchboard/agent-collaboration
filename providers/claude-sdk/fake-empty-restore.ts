import type { Options } from "../../verification/node_modules/@anthropic-ai/claude-agent-sdk/sdk.js";
import { z } from "zod";

const missing = new Set<string>();

// Release the failed initialization only after the stream has closed. That
// forces the failed reader to run first on every test without a timer.
export function emptyRestore(o: Options): object | undefined {
  if (o.cwd?.startsWith("/empty-") && o.resume) {
    missing.add(o.resume);
    const cause = Error(
      `Claude Code returned an error result: No conversation found with session ID: ${o.resume}`,
    );
    const closed = Promise.withResolvers<void>();
    return {
      [Symbol.asyncIterator](): AsyncIterator<never> {
        return { next: () => Promise.reject(cause) };
      },
      async initializationResult(): Promise<never> {
        await closed.promise;
        throw cause;
      },
      close(): void {
        closed.resolve();
      },
    };
  }
  if (o.cwd?.startsWith("/empty-") && (!o.sessionId || !missing.delete(o.sessionId)))
    throw Error("create did not follow a resume of the same ID");
  if (
    o.cwd === "/empty-settings" &&
    (o.permissionMode !== "default" ||
      o.model !== "sonnet" ||
      o.effort !== "high" ||
      o.additionalDirectories?.[0] !== "/extra" ||
      o.plugins?.[0]?.path !== "/plugin" ||
      !o.mcpServers?.fixture ||
      !z.object({ fastMode: z.literal(true) }).safeParse(o.settings).success)
  )
    throw Error("restore options changed");

  return undefined;
}
