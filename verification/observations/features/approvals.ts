import { existsSync, rmSync } from "node:fs";
import { join } from "node:path";
import { z } from "zod";
import { CheckList, type CheckRow } from "./report.ts";
import { waitFor, type RouterCli } from "./router-cli.ts";
import { closeSession, newMark, startAndAsk } from "./session-work.ts";
import type { AgentProgram, StartSettings } from "./target.ts";

const pageSchema = z.looseObject({
  value: z.looseObject({
    items: z.array(
      z.looseObject({ requestId: z.string(), state: z.looseObject({ kind: z.string() }) }),
    ),
    next: z.string().nullish(),
  }),
});
const requestSchema = z.looseObject({
  value: z.looseObject({
    view: z.looseObject({
      offer: z.looseObject({
        title: z.string(),
        description: z.string().nullish(),
        subject: z.string().nullish(),
        options: z.array(z.looseObject({ id: z.number(), effect: z.string(), lasts: z.unknown() })),
      }),
    }),
  }),
});

interface WaitingRequest {
  readonly requestId: string;
  readonly allowOnce: number;
  readonly decline: number;
}

/** Every waiting request, page by page. */
async function* waitingRequests(cli: RouterCli): AsyncGenerator<string> {
  let cursor: string | null | undefined;
  do {
    const from = cursor == null ? [] : ["--cursor", cursor];
    const page = pageSchema.parse(await cli.call(["approval", "list", ...from]));
    for (const item of page.value.items) {
      if (item.state.kind === "waiting") yield item.requestId;
    }
    cursor = page.value.next;
  } while (cursor != null);
}

/** Only this run's own command is ever answered; any other request stays untouched. */
async function findRequest(cli: RouterCli, file: string): Promise<WaitingRequest | undefined> {
  for await (const requestId of waitingRequests(cli)) {
    const request = requestSchema.safeParse(await cli.call(["approval", "read", requestId]));
    if (!request.success) continue;
    const { offer } = request.data.value.view;
    const text = `${offer.title} ${offer.subject ?? ""} ${offer.description ?? ""}`;
    if (!text.includes(`touch ${file}`)) continue;
    const allow = offer.options.find(
      (option) =>
        option.effect === "allow" && JSON.stringify(option.lasts) === '{"kind":"thisRequest"}',
    );
    const decline = offer.options.find((option) => option.effect === "decline");
    if (allow === undefined || decline === undefined) {
      throw new Error("the request offers no allow and decline for this one time");
    }
    return { requestId, allowOnce: allow.id, decline: decline.id };
  }
  return undefined;
}

async function checkAnswer(
  cli: RouterCli,
  list: CheckList,
  program: AgentProgram,
  asking: StartSettings,
  allow: boolean,
): Promise<void> {
  const word = allow ? "allowed" : "declined";
  const file = `${newMark(word)}.txt`;
  const path = join(cli.target.folder, file);
  const turn = startAndAsk(
    cli,
    program,
    asking,
    "write-restricted",
    `This is a check of permissions. Run exactly this shell command once: touch ${file}   Then answer in one line whether it worked. If it is refused, say so and stop; do not try another way.`,
  ).then(
    (value) => ({ value }),
    (error: unknown) => ({ error }),
  );
  const answered = await list.run(`its request reaches this chat and can be ${word}`, async () => {
    const early = turn.then((result) => {
      if ("error" in result) throw result.error;
      throw new Error(`it ended without asking: ${result.value.answer}`);
    });
    const request = await Promise.race([
      early,
      waitFor("no request arrived", 150, () => findRequest(cli, file)),
    ]);
    const option = allow ? request.allowOnce : request.decline;
    await cli.call(["approval", "decide", request.requestId, "--option", String(option)]);
    return { value: true, observed: request.requestId };
  });
  const effect = allow ? "then the command runs" : "then the command does not run";
  const result = await turn;
  if (answered === undefined) {
    list.notRun([effect], "no answered request");
  } else {
    await list.run(effect, async () => {
      if ("error" in result) throw result.error;
      if (existsSync(path) !== allow) {
        throw new Error(allow ? "the file is missing" : "the file exists");
      }
      return { value: true, observed: result.value.answer };
    });
  }
  rmSync(path, { force: true });
  if ("value" in result) {
    await list.run(`the session that was ${word} can be closed`, async () => {
      await closeSession(cli, result.value.session);
      return { value: true, observed: "closed" };
    });
  }
}

/** A session asks, whoever started it answers, and the session goes on accordingly. */
export async function checkApprovals(cli: RouterCli): Promise<readonly CheckRow[]> {
  const rows = await Promise.all(
    cli.target.programs.map(async (program) => {
      const list = new CheckList("approvals", program.name);
      if (program.asking === undefined) {
        list.notRun(["a request is allowed", "a request is declined"], "no asking mode is named");
        return list.rows;
      }
      await checkAnswer(cli, list, program, program.asking, true);
      await checkAnswer(cli, list, program, program.asking, false);
      return list.rows;
    }),
  );
  return rows.flat();
}
