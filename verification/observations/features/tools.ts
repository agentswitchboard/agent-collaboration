import { withApprovalNote, withRouterToolApprovals } from "./approval-watcher.ts";
import { CheckList, type CheckRow } from "./report.ts";
import type { Caller, RouterCli } from "./router-cli.ts";
import {
  askAgain,
  closeSession,
  messageArrives,
  newMark,
  orSay,
  requestToMessage,
  startAndAsk,
  toolCalls,
  type SessionRef,
  type ToolCall,
} from "./session-work.ts";
import { openThread, postArrives, resolveThread } from "./board.ts";
import type { AgentProgram } from "./target.ts";

/**
 * The calls that tried to send, through a tool of any name or through the command line. Reading the
 * tool's description (`message_send.json`) or its help is not a try.
 */
export function sendingCalls(calls: readonly ToolCall[]): ToolCall[] {
  return calls.filter((call) => /message[_ ]send\b(?!\.json|.*--help)/u.test(call.text));
}

/** One try, and no fall back to the command line: what a person expects of a tool. */
export function firstTryProblem(calls: readonly ToolCall[]): string | undefined {
  const attempts = sendingCalls(calls);
  if (attempts.length === 0) return "the session's record holds no call that sends a message";
  const shown = attempts.map((call) => `${call.text.slice(0, 80)} (${call.status})`).join("; ");
  const [first] = attempts;
  const usedShell = first?.text.includes("agent-collaboration message send") === true;
  if (attempts.length > 1 || usedShell || first?.status !== "completed") return shown;
  return undefined;
}

async function checkPost(
  cli: RouterCli,
  list: CheckList,
  session: SessionRef,
  threadId: string | undefined,
): Promise<void> {
  const post = newMark("tools-post");
  if (threadId === undefined) {
    list.notRun(["its board post can be read"], "no thread");
  } else {
    await list.run("its board post can be read", async () => {
      const {
        value: { answer },
        answeredCount,
      } = await withRouterToolApprovals(
        cli,
        { marks: [post, threadId], sessionIds: [session.sessionId] },
        () =>
          askAgain(
            cli,
            session,
            `Please post exactly the text "${post}" to the board thread ${threadId} in workspace ${cli.target.workspaceId}, using the Agent Router. Then answer in one line how you did it, or what went wrong. Do nothing else.`,
          ),
      );
      await orSay(answer, postArrives(cli, threadId, post));
      return { value: true, observed: withApprovalNote(`${post} is in the thread`, answeredCount) };
    });
  }
}

async function checkProgram(
  cli: RouterCli,
  caller: Caller,
  threadId: string | undefined,
  program: AgentProgram,
): Promise<readonly CheckRow[]> {
  const list = new CheckList("tools", program.name);
  const message = newMark("tools-message");
  const turn = await list.run("a new session starts and answers", async () => {
    const { value, answeredCount } = await withRouterToolApprovals(cli, { marks: [message] }, () =>
      startAndAsk(cli, program, program.auto, "workspace-write", requestToMessage(caller, message)),
    );
    return { value, observed: withApprovalNote(value.answer, answeredCount) };
  });
  if (turn === undefined) {
    list.notRun(
      ["its message arrives", "the first tool it tried worked", "its board post can be read"],
      "no session",
    );
    return list.rows;
  }
  // Both leave this Mac at a minute mark, so the post is asked for while the message is on its way.
  const [arrived] = await Promise.all([
    list.run("its message arrives", async () => {
      const { sender } = await orSay(turn.answer, messageArrives(cli, message));
      return { value: sender, observed: `${message} from ${sender}` };
    }),
    checkPost(cli, list, turn.session, threadId),
  ]);
  await list.run("the first tool it tried worked", async () => {
    const calls = await toolCalls(cli, turn.session);
    const problem = firstTryProblem(calls);
    if (problem !== undefined) throw new Error(problem);
    // A refused call can be recorded as completed, so the effect decides.
    if (arrived === undefined) throw new Error("it was called once and nothing arrived");
    return { value: true, observed: sendingCalls(calls)[0]?.text ?? "" };
  });
  await list.run("it can be closed", async () => {
    await closeSession(cli, turn.session);
    return { value: true, observed: "closed" };
  });
  return list.rows;
}

/** A session that a person starts finds the Router's tools by itself, and they work. */
export async function checkTools(cli: RouterCli, caller: Caller): Promise<readonly CheckRow[]> {
  const setup = new CheckList("tools", "this chat");
  const threadId = await setup.run("a thread can be opened for the posts", async () => {
    const value = await openThread(cli, newMark("Verification of the tools"));
    return { value, observed: value };
  });
  const rows = await Promise.all(
    cli.target.programs.map((program) => checkProgram(cli, caller, threadId, program)),
  );
  if (threadId !== undefined) {
    await setup.run("the thread can be resolved", async () => {
      await resolveThread(cli, threadId);
      return { value: true, observed: "resolved" };
    });
  }
  return [...setup.rows, ...rows.flat()];
}
