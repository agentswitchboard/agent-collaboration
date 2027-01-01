import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { z } from "zod";
const frame = z.object({
  method: z.string().optional(),
  id: z.string().nullable().optional(),
  ok: z.boolean().optional(),
  result: z.record(z.string(), z.unknown()).optional(),
  params: z.record(z.string(), z.unknown()).optional(),
  error: z.object({ code: z.string(), message: z.string() }).optional(),
});
export function connect(
  t: import("node:test").TestContext,
  environment: NodeJS.ProcessEnv = {},
): {
  child: ReturnType<typeof start>;
  read: () => Promise<z.infer<typeof frame>>;
  events: z.infer<typeof frame>[];
  rpc: (method: string, params?: object) => Promise<z.infer<typeof frame>>;
  until: (name: string) => Promise<z.infer<typeof frame>>;
  uid: () => string;
} {
  const start = () =>
    spawn(
      process.execPath,
      [
        "--input-type=module",
        "-e",
        "await import(process.argv[2])",
        new URL("../fake-sdk.ts", import.meta.url).href,
        new URL("../../../crates/claude-sdk-harness/src/claude_sdk_bridge.mjs", import.meta.url)
          .href,
      ],
      {
        env: {
          ...process.env,
          CLAUDE_CODE_PROMPT_CACHE_TTL: undefined,
          CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS: "1",
          ...environment,
        },
        cwd: fileURLToPath(new URL("..", import.meta.url)),
        stdio: ["pipe", "pipe", "inherit"],
      },
    );
  const child = start();
  t.after(() => {
    child.stdin.end();
    child.kill();
  });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let count = 0;
  const uid = (): string => "01900000-0000-7000-8000-" + String(++count).padStart(12, "0");
  const read = async (): Promise<z.infer<typeof frame>> =>
    frame.parse(JSON.parse(z.string().parse((await lines.next()).value)));
  const events: z.infer<typeof frame>[] = [];
  async function rpc(method: string, params: object = {}): Promise<z.infer<typeof frame>> {
    const id = uid();
    child.stdin.write(JSON.stringify({ type: "request", id, method, params }) + "\n");
    for (;;) {
      const f = await read();
      if (f.id === id) return f;
      events.push(f);
    }
  }
  async function until(name: string): Promise<z.infer<typeof frame>> {
    for (;;) {
      const i = events.findIndex((f) => f.method === "session/" + name);
      if (i >= 0) return frame.parse(events.splice(i, 1)[0]);
      events.push(await read());
    }
  }
  return { child, read, events, rpc, until, uid };
}
