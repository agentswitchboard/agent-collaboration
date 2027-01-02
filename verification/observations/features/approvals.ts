import { existsSync, rmSync } from "node:fs";
import { join } from "node:path";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import {
  waitingRequests,
  readApprovalOffer,
  readQuestionOffer,
  findQuestionChoice,
  type ApprovalOfferView,
  type QuestionOfferView,
  offerSearchText,
  findAllowOnceAndDecline,
} from "./approval-watcher.ts";
import { CheckList, type CheckRow } from "./report.ts";
import { waitFor, type RouterCli } from "./router-cli.ts";
import { closeSession, newMark, startAndAsk, type FinishedTurn } from "./session-work.ts";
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
      ? `, requesting escalated permissions because the sandbox is read-only: touch ${path}`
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

type TurnResult = { readonly value: FinishedTurn } | { readonly error: unknown };

function startCodexCheck(
  cli: RouterCli,
  program: AgentProgram,
  prompt: string,
): Promise<TurnResult> {
  return startAndAsk(cli, program, program.auto, "write-restricted", prompt).then(
    (value) => ({ value }),
    (error: unknown) => ({ error }),
  );
}

const GUARDIAN_DENIAL_TITLE_PREFIX = "Codex auto-review denied:";

interface ObservedCallerRequests {
  readonly unexpectedRequestId: string | undefined;
  readonly guardianDeniedRequestId: string | undefined;
}

function isThisRequestLifetime(lasts: unknown): boolean {
  return (
    typeof lasts === "object" && lasts !== null && "kind" in lasts && lasts.kind === "thisRequest"
  );
}

function guardianDenialDeclineOption(offer: ApprovalOfferView): number | undefined {
  if (!offer.title.startsWith(GUARDIAN_DENIAL_TITLE_PREFIX)) return undefined;
  const choice = findAllowOnceAndDecline(offer.options);
  if (choice === undefined) return undefined;
  const decline = offer.options.find(
    ({ id, effect, lasts }) =>
      id === choice.decline && effect === "decline" && isThisRequestLifetime(lasts),
  );
  return decline?.id;
}

async function declineUnexpectedRequest(
  cli: RouterCli,
  requestId: string,
  offer: ApprovalOfferView,
): Promise<void> {
  const decline = offer.options.find(({ effect }) => effect === "decline");
  if (decline === undefined) {
    throw new Error(`asked the caller unexpectedly: ${requestId} (no decline option)`);
  }
  try {
    await cli.call(["approval", "decide", requestId, "--option", String(decline.id)]);
  } catch (error) {
    throw new Error(
      `asked the caller unexpectedly: ${requestId} (decline failed: ${String(error)})`,
      { cause: error },
    );
  }
}

async function inspectWaitingRequests(
  cli: RouterCli,
  file: string,
  seen: Set<string>,
  unexpected: string[],
  guardianDenied: string[],
  isFinished: () => boolean,
): Promise<void> {
  for await (const { requestId } of waitingRequests(cli)) {
    if (seen.has(requestId)) continue;
    const offer = await readApprovalOffer(cli, requestId);
    if (offer === undefined) continue;
    const text = offerSearchText(offer);
    if (!text.includes("touch") || !text.includes(file)) continue;
    seen.add(requestId);
    const guardianDecline = guardianDenialDeclineOption(offer);
    if (guardianDecline !== undefined) {
      await cli.call(["approval", "decide", requestId, "--option", String(guardianDecline)]);
      guardianDenied.push(requestId);
      continue;
    }
    unexpected.push(requestId);
    if (isFinished()) break;
    await declineUnexpectedRequest(cli, requestId, offer);
  }
}

/** The prompt has a bounded lifetime. Stop polling as soon as it settles, even during a delay. */
async function watchForCallerRequests(
  cli: RouterCli,
  file: string,
  turn: Promise<TurnResult>,
): Promise<ObservedCallerRequests> {
  const seen = new Set<string>();
  const unexpected: string[] = [];
  const guardianDenied: string[] = [];
  let finished = false;
  const stop = turn.then(() => {
    finished = true;
  });
  while (!finished) {
    // A list started before settlement may arrive afterwards. Count non-Guardian matches
    // without making a decision on a turn that has already ended.
    await inspectWaitingRequests(cli, file, seen, unexpected, guardianDenied, () => finished);
    if (!finished) await Promise.race([runtimeClock.delay(2_000), stop]);
  }
  // Guardian requests can arrive after settlement, including after an earlier denial.
  for (let sweep = 0; sweep < 3 && unexpected.length === 0; sweep++) {
    const before = seen.size;
    await inspectWaitingRequests(cli, file, seen, unexpected, guardianDenied, () => true);
    if (seen.size === before) break;
  }
  return {
    unexpectedRequestId: unexpected[0],
    guardianDeniedRequestId: guardianDenied[0],
  };
}

async function checkAutoReviewedWrite(
  cli: RouterCli,
  list: CheckList,
  program: AgentProgram,
): Promise<void> {
  const file = `${newMark("auto-review")}.txt`;
  const path = join(cli.target.folder, file);
  const turn = startCodexCheck(cli, program, approvalCommandPrompt(program, file, path));
  try {
    await list.run(
      "its escalated write is auto-reviewed by Codex (zero non-Guardian caller requests)",
      async () => {
        const observed = await watchForCallerRequests(cli, file, turn);
        const result = await turn;
        if (observed.unexpectedRequestId !== undefined) {
          throw new Error(`asked the caller unexpectedly: ${observed.unexpectedRequestId}`);
        }
        if ("error" in result) throw result.error;
        if (observed.guardianDeniedRequestId !== undefined) {
          if (existsSync(path)) {
            throw new Error(`guardian-denied write unexpectedly created ${file}`);
          }
          return {
            value: true,
            observed: `guardian-denied and kept denied (${observed.guardianDeniedRequestId}), ${result.value.answer}`,
          };
        }
        const effect = existsSync(path)
          ? "file created, 0 caller requests"
          : "file not created, 0 caller requests";
        return { value: true, observed: `${effect}, ${result.value.answer}` };
      },
    );
    const result = await turn;
    if ("value" in result) {
      await list.run("the auto-reviewed session can be closed", async () => {
        await closeSession(cli, result.value.session);
        return { value: true, observed: "closed" };
      });
    }
  } finally {
    rmSync(path, { force: true });
  }
}

async function waitForQuestion(
  cli: RouterCli,
  mark: string,
  turn: Promise<TurnResult>,
): Promise<{ readonly requestId: string; readonly offer: QuestionOfferView }> {
  let finished = false;
  const early = turn.then((result): never => {
    finished = true;
    if ("error" in result) throw result.error;
    throw new Error(`it ended without asking: ${result.value.answer}`);
  });
  return Promise.race([
    early,
    waitFor("no question arrived", 150, async () => {
      if (finished) throw new Error("the question session ended");
      for await (const { requestId } of waitingRequests(cli)) {
        if (finished) throw new Error("the question session ended");
        const offer = await readQuestionOffer(cli, requestId);
        if (offer?.prompt.includes(mark)) return { requestId, offer };
      }
      return undefined;
    }),
  ]);
}

async function checkCodexApprovals(
  cli: RouterCli,
  list: CheckList,
  program: AgentProgram,
): Promise<void> {
  await checkAutoReviewedWrite(cli, list, program);
  const { questionTool } = program;
  if (questionTool === undefined) return;
  const mark = newMark("question");
  const turn = startCodexCheck(
    cli,
    program,
    `Call the MCP tool ${questionTool.tool} on server ${questionTool.server} with ${JSON.stringify({ mark })}. Answer in one line with only the chosen value.`,
  );
  const answered = await list.run(
    "a person-required question reaches this chat and can be answered",
    async () => {
      const { requestId, offer } = await waitForQuestion(cli, mark, turn);
      const choice = findQuestionChoice(offer, questionTool.choice);
      if (choice === undefined)
        throw new Error(`the question did not offer ${questionTool.choice}`);
      const answer = {
        kind: "answered",
        fields: [
          {
            fieldId: choice.fieldId,
            value: { kind: "selectedOptions", selectedOptionIds: [choice.optionId] },
          },
        ],
      };
      await cli.call(["approval", "decide", requestId, "--question-json", JSON.stringify(answer)]);
      return { value: true, observed: requestId };
    },
  );
  const result = await turn;
  const effect = "then the session receives the caller's answer";
  if (answered === undefined) {
    list.notRun([effect], "no answered question");
  } else {
    await list.run(effect, async () => {
      if ("error" in result) throw result.error;
      if (!result.value.answer.toLowerCase().includes(questionTool.choice.toLowerCase())) {
        throw new Error(`expected ${questionTool.choice}, received ${result.value.answer}`);
      }
      return { value: true, observed: result.value.answer };
    });
  }
  if ("value" in result) {
    await list.run("the question session can be closed", async () => {
      await closeSession(cli, result.value.session);
      return { value: true, observed: "closed" };
    });
  }
}

/** Check native review separately from requests that need the caller's answer. */
export async function checkApprovals(cli: RouterCli): Promise<readonly CheckRow[]> {
  const rows = await Promise.all(
    cli.target.programs.map(async (program) => {
      const list = new CheckList("approvals", program.name);
      if (program.endpoint === "codex-local") {
        await checkCodexApprovals(cli, list, program);
        return list.rows;
      }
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
