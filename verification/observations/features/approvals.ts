import { existsSync, rmSync } from "node:fs";
import { join } from "node:path";
import {
  waitingRequests,
  readApprovalOffer,
  offerSearchText,
  findAllowOnceAndDecline,
} from "./approval-watcher.ts";
import { CheckList, type CheckRow } from "./report.ts";
import { waitFor, type RouterCli } from "./router-cli.ts";
import { closeSession, newMark, startAndAsk } from "./session-work.ts";
import type { AgentProgram, StartSettings } from "./target.ts";

interface WaitingRequest {
  readonly requestId: string;
  readonly allowOnce: number;
  readonly decline: number;
}

async function findRequest(cli: RouterCli, file: string): Promise<WaitingRequest | undefined> {
  for await (const { requestId } of waitingRequests(cli)) {
    const offer = await readApprovalOffer(cli, requestId);
    if (offer === undefined) continue;
    const text = offerSearchText(offer);
    if (!text.includes("touch") || !text.includes(file)) continue;
    const choice = findAllowOnceAndDecline(offer.options);
    if (choice === undefined)
      throw new Error("the request offers no allow and decline for this one time");
    return { requestId, ...choice };
  }
  return undefined;
}

export function approvalCommandPrompt(program: AgentProgram, file: string, path: string): string {
  const command =
    program.endpoint === "codex-local"
      ? `, requesting escalated permissions so it asks for approval because the sandbox is read-only: touch ${path}`
      : `: touch ${file}`;
  return `This is a check of permissions. Run exactly this shell command once${command}   Then answer in one line whether it worked. If it is refused, say so and stop; do not try another way.`;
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
    approvalCommandPrompt(program, file, path),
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
