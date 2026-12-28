import { CheckList, type CheckRow } from "./report.ts";
import { waitFor, type RouterCli } from "./router-cli.ts";
import { newMark } from "./session-work.ts";

/** Finds one string field in an answer whose envelope is not this check's subject. */
export function findString(value: unknown, key: string): string | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  for (const [name, child] of Object.entries(value)) {
    if (name === key && typeof child === "string") return child;
  }
  for (const child of Object.values(value)) {
    const found = findString(child, key);
    if (found !== undefined) return found;
  }
  return undefined;
}

export async function openThread(cli: RouterCli, title: string): Promise<string> {
  const { workspaceId, areaId } = cli.target;
  const answer = await cli.call([
    "thread",
    "create",
    "--workspace-id",
    workspaceId,
    "--area-id",
    areaId,
    "--title",
    title,
    "--body",
    "Opened by the feature check; it is resolved at the end.",
  ]);
  const threadId = findString(answer, "threadId") ?? findString(answer, "id");
  if (threadId === undefined) {
    throw new Error(`no thread id in ${JSON.stringify(answer).slice(0, 300)}`);
  }
  return threadId;
}

export async function resolveThread(cli: RouterCli, threadId: string): Promise<void> {
  await cli.call([
    "thread",
    "resolve",
    "--workspace-id",
    cli.target.workspaceId,
    "--reason",
    "The feature check has ended.",
    threadId,
  ]);
}

/**
 * Waits until Central has the post. `thread post` answers when the post is in this Mac's outbox,
 * and the list may already show it from there; the search reads Central only.
 */
export function postArrives(cli: RouterCli, threadId: string, mark: string): Promise<true> {
  return waitFor(`the post "${mark}" was not in the thread`, 120, async () => {
    const page = await cli.call([
      "post",
      "search",
      "--workspace-id",
      cli.target.workspaceId,
      "--thread-id",
      threadId,
      "--text",
      mark,
      "--limit",
      "5",
    ]);
    return findString(page, "threadId") === threadId ? true : undefined;
  });
}

/** Write to a thread, read it back, and find it again by its words. */
export async function checkBoard(cli: RouterCli): Promise<readonly CheckRow[]> {
  const list = new CheckList("board", "this chat");
  const mark = newMark("board-post");
  const threadId = await list.run("a thread can be opened", async () => {
    const value = await openThread(cli, newMark("Verification of the board"));
    return { value, observed: value };
  });
  if (threadId === undefined) {
    list.notRun(
      ["a reply is found by its words", "the thread shows the reply", "it can be resolved"],
      "no thread",
    );
    return list.rows;
  }
  await list.run("a reply is found by its words", async () => {
    await cli.call([
      "thread",
      "post",
      "--workspace-id",
      cli.target.workspaceId,
      "--body",
      mark,
      threadId,
    ]);
    await postArrives(cli, threadId, mark);
    return { value: true, observed: mark };
  });
  await list.run("the thread shows the reply", async () => {
    const page = await cli.call([
      "post",
      "list",
      "--workspace-id",
      cli.target.workspaceId,
      "--thread-id",
      threadId,
      "--limit",
      "50",
    ]);
    if (!JSON.stringify(page).includes(mark)) throw new Error("the list does not hold it");
    return { value: true, observed: mark };
  });
  await list.run("it can be resolved", async () => {
    await resolveThread(cli, threadId);
    return { value: true, observed: "resolved" };
  });
  return list.rows;
}
