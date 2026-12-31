import { homedir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { withApprovalNote, withRouterToolApprovals } from "./approval-watcher.ts";
import { CheckList, type CheckRow } from "./report.ts";
import type { Caller, RouterCli } from "./router-cli.ts";
import {
  type SessionRef,
  askAgain,
  closeSession,
  messageArrives,
  newMark,
  orSay,
  requestToMessage,
  sendMessage,
  startAndAsk,
  startOnOtherMac,
  startWithoutMessage,
} from "./session-work.ts";
import type { AgentProgram, Target } from "./target.ts";

/** What the session is asked to do so that a session of its own has to do real work. */
export function requestForHelper(program: AgentProgram, folder: string, task: string): string {
  const { mode, model, effort } = program.auto;
  const settings = [
    `endpoint ${program.endpoint}`,
    ...(mode === undefined ? [] : [`mode ${mode}`]),
    ...(model === undefined ? [] : [`model ${model}`]),
    ...(effort === undefined ? [] : [`effort ${effort}`]),
  ].join(", ");
  return [
    "Please start one new session of your own through the Agent Router (a delegate),",
    `with ${settings}, access workspace-write, working directory ${folder}.`,
    "Do not use a built-in subagent. Give that session exactly this task and wait for it:",
    `<<${task}>>`,
    "Then answer in one line what it said, or what went wrong. Do nothing else.",
  ].join(" ");
}

function verifyRegisteredWorkspace(target: Target, session: SessionRef): void {
  const directory =
    target.serviceDirectory ?? join(homedir(), ".codex-router", "agent-communication");
  const log = new DatabaseSync(join(directory, "session-log.sqlite"), { readOnly: true });
  try {
    const rows = log
      .prepare(
        "SELECT CASE WHEN length(CAST(workspace_id AS BLOB)) = 36 THEN workspace_id END AS workspace " +
          "FROM session_headers WHERE agent_session_id = ? LIMIT 2",
      )
      .all(session.sessionId);
    if (rows.length !== 1 || rows[0]?.workspace !== target.workspaceId) {
      throw new Error(
        `Expected one header in the target workspace before the first message, found ${rows.length} row(s)`,
      );
    }
  } finally {
    log.close();
  }
}

async function checkOnThisMac(
  cli: RouterCli,
  caller: Caller,
  program: AgentProgram,
): Promise<readonly CheckRow[]> {
  const list = new CheckList("sessions", `${program.name}, this Mac`);
  await list.run("an empty session accepts its first message", async () => {
    const session = await startWithoutMessage(cli, program, program.auto, "workspace-write");
    try {
      verifyRegisteredWorkspace(cli.target, session);
      const mark = newMark("first");
      const turn = await askAgain(cli, session, `Reply with only this word: ${mark}`);
      if (turn.session.sessionId !== session.sessionId || !turn.answer.includes(mark)) {
        throw new Error(`Expected the new session to answer with ${mark}, got: ${turn.answer}`);
      }
      return { value: true, observed: `workspace verified before first message, received ${mark}` };
    } finally {
      await closeSession(cli, session);
    }
  });
  const word = newMark("remember");
  const helperMark = newMark("helper");
  const first = await list.run("it starts and answers", async () => {
    const value = await startAndAsk(
      cli,
      program,
      program.auto,
      "workspace-write",
      `Remember this word for later: ${word}. Answer only with OK.`,
    );
    return { value, observed: value.answer };
  });
  if (first === undefined) {
    list.notRun(
      ["it still knows what it was told", "a session of its own does the work", "it can be closed"],
      "no session",
    );
    return list.rows;
  }
  await list.run("it still knows what it was told", async () => {
    const { answer } = await askAgain(
      cli,
      first.session,
      "Which word did I ask you to remember? Answer only with that word.",
    );
    if (!answer.includes(word)) throw new Error(`expected ${word}, got: ${answer}`);
    return { value: true, observed: answer };
  });
  await list.run("a session of its own does the work", async () => {
    const parentMark = newMark("parent");
    const parentTurn = await withRouterToolApprovals(
      cli,
      { marks: [parentMark], sessionIds: [first.session.sessionId] },
      () => askAgain(cli, first.session, requestToMessage(caller, parentMark)),
    );
    const parent = await orSay(parentTurn.value.answer, messageArrives(cli, parentMark));
    const helperTurn = await withRouterToolApprovals(
      cli,
      {
        marks: [helperMark],
        sessionIds: [first.session.sessionId, ...parentTurn.matchedSessionIds],
      },
      async () => {
        const delegated = await askAgain(
          cli,
          first.session,
          requestForHelper(program, cli.target.folder, requestToMessage(caller, helperMark)),
        );
        return orSay(delegated.answer, messageArrives(cli, helperMark));
      },
    );
    if (helperTurn.value.sender === parent.sender) {
      throw new Error("the first session sent the message itself; no second session did");
    }
    return {
      value: true,
      observed: withApprovalNote(
        `${helperMark} came from another session than its parent`,
        parentTurn.answeredCount + helperTurn.answeredCount,
      ),
    };
  });
  await list.run("it can be closed", async () => {
    await closeSession(cli, first.session);
    return { value: true, observed: "closed" };
  });
  return list.rows;
}

export function isRemoteProgramUnavailable(error: unknown): boolean {
  return (
    error instanceof Error &&
    /is not ready on that Mac:\s*not installed, switched off, or not signed in/iu.test(
      error.message,
    )
  );
}

async function checkOnOtherMac(
  cli: RouterCli,
  caller: Caller,
  program: AgentProgram,
  otherMac: NonNullable<Target["otherMac"]>,
): Promise<readonly CheckRow[]> {
  const list = new CheckList("sessions", `${program.name}, ${otherMac.label}`);
  const mark = newMark("other-mac");
  let session: SessionRef;
  try {
    session = await startOnOtherMac(cli, program, otherMac.machineId, otherMac.folder);
    list.add("it starts", "passed", session.sessionId);
  } catch (error) {
    const reason = error instanceof Error ? error.message : String(error);
    if (isRemoteProgramUnavailable(error)) {
      list.notRun(["it starts", "a message to it is answered", "it can be closed"], reason);
      return list.rows;
    }
    list.add("it starts", "failed", reason);
    list.notRun(["a message to it is answered", "it can be closed"], "no session");
    return list.rows;
  }
  await list.run("a message to it is answered", async () => {
    const {
      value: { sender },
      answeredCount,
    } = await withRouterToolApprovals(
      cli,
      { marks: [mark], sessionIds: [session.sessionId] },
      async () => {
        await sendMessage(
          cli,
          { machineId: otherMac.machineId, sessionId: session.sessionId },
          requestToMessage(caller, mark),
        );
        return messageArrives(cli, mark, 360);
      },
    );
    return { value: sender, observed: withApprovalNote(`${mark} from ${sender}`, answeredCount) };
  });
  await list.run("it can be closed", async () => {
    await closeSession(cli, session, otherMac.machineId);
    return { value: true, observed: "closed" };
  });
  return list.rows;
}

/** Start, talk to, delegate to and close a session of every program, on every Mac. */
export async function checkSessions(cli: RouterCli, caller: Caller): Promise<readonly CheckRow[]> {
  const { programs, otherMac } = cli.target;
  const rows = await Promise.all([
    ...programs.map((program) => checkOnThisMac(cli, caller, program)),
    ...(otherMac === undefined
      ? []
      : programs.map((program) => checkOnOtherMac(cli, caller, program, otherMac))),
  ]);
  const missing = new CheckList("sessions", "the other Mac");
  if (otherMac === undefined) {
    missing.notRun(["sessions on another Mac"], "the target names no other Mac");
  }
  return [...rows.flat(), ...missing.rows];
}
