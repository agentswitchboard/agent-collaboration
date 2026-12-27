import { readFileSync, writeFileSync } from "node:fs";
import { z } from "zod";
import { CheckList, type CheckRow } from "./report.ts";
import type { RouterCli } from "./router-cli.ts";

/** Ids only: the file may be kept as evidence, so it holds no text, title or folder. */
const inventorySchema = z.strictObject({
  routerVersion: z.string(),
  kinds: z.record(z.string(), z.array(z.string())),
});
export type Inventory = z.infer<typeof inventorySchema>;

interface Kind {
  readonly name: string;
  readonly command: readonly string[];
  readonly idKey: string;
  /** The option and the answer's field that lead to the next page; absent for one page. */
  readonly next?: { readonly option: string; readonly key: string };
}

function kindsOf(cli: RouterCli): Kind[] {
  const { workspaceId, programs } = cli.target;
  return [
    ...programs.map(({ endpoint }) => ({
      name: `sessions of ${endpoint}`,
      command: [
        "sessions",
        "list",
        "--endpoint",
        endpoint,
        "--view",
        "stored",
        "--any",
        "--source",
        "all",
        "--page-size",
        "100",
      ],
      idKey: "sessionId",
      next: { option: "--cursor", key: "nextCursor" },
    })),
    { name: "messages", command: ["message", "inbox", "--limit", "50"], idKey: "messageId" },
    { name: "wakes", command: ["wake", "list"], idKey: "wakeId" },
    { name: "schedules", command: ["schedule", "list"], idKey: "scheduleId" },
    { name: "workspaces", command: ["workspace", "list", "--limit", "50"], idKey: "workspaceId" },
    {
      name: "threads",
      command: ["thread", "list", "--workspace-id", workspaceId, "--limit", "50"],
      idKey: "threadId",
    },
  ];
}

/** Every value of `key`, wherever the answer keeps it. */
export function collectStrings(value: unknown, key: string, into = new Set<string>()): Set<string> {
  if (typeof value !== "object" || value === null) return into;
  for (const [name, child] of Object.entries(value)) {
    if (name === key && typeof child === "string") into.add(child);
    else collectStrings(child, key, into);
  }
  return into;
}

async function* pages(cli: RouterCli, kind: Kind): AsyncGenerator<Set<string>> {
  let position: string | undefined;
  do {
    const from =
      position === undefined || kind.next === undefined ? [] : [kind.next.option, position];
    const answer = await cli.call([...kind.command, ...from], 120);
    yield collectStrings(answer, kind.idKey);
    position = kind.next === undefined ? undefined : [...collectStrings(answer, kind.next.key)][0];
  } while (position !== undefined);
}

/** Before the upgrade: the newest page of each kind. */
export async function saveInventory(cli: RouterCli, file: string): Promise<Inventory> {
  const kinds: Record<string, string[]> = {};
  for (const kind of kindsOf(cli)) {
    for await (const ids of pages(cli, kind)) {
      // A kind without further pages loses its oldest entries to new ones, so half is kept.
      kinds[kind.name] = kind.next === undefined ? [...ids].slice(0, 25) : [...ids];
      break;
    }
  }
  const inventory = { routerVersion: (await cli.caller()).routerVersion, kinds };
  writeFileSync(file, `${JSON.stringify(inventory, null, 2)}\n`, { mode: 0o600 });
  return inventory;
}

/** After the upgrade: everything that was listed before is still listed. */
export async function checkUpgrade(
  cli: RouterCli,
  file: string | undefined,
): Promise<readonly CheckRow[]> {
  const list = new CheckList("upgrade", "this Mac");
  if (file === undefined) {
    list.notRun(["what was there before is still there"], "no --before file was given");
    return list.rows;
  }
  const before = inventorySchema.parse(JSON.parse(readFileSync(file, "utf8")));
  for (const kind of kindsOf(cli)) {
    const expected = before.kinds[kind.name] ?? [];
    await list.run(`${kind.name} from ${before.routerVersion} are still there`, async () => {
      const missing = new Set(expected);
      for await (const ids of pages(cli, kind)) {
        for (const id of ids) missing.delete(id);
        if (missing.size === 0) break;
      }
      if (missing.size > 0) {
        throw new Error(
          `${missing.size} of ${expected.length} are gone: ${[...missing].slice(0, 3).join(", ")}`,
        );
      }
      return { value: true, observed: `all ${expected.length}` };
    });
  }
  return list.rows;
}
