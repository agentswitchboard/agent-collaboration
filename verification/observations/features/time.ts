import { withApprovalNote, withRouterToolApprovals } from "./approval-watcher.ts";
import { findString } from "./board.ts";
import { CheckList, type CheckRow } from "./report.ts";
import type { Caller, RouterCli } from "./router-cli.ts";
import {
  closeSession,
  messageArrives,
  newMark,
  nextFiveMinuteMark,
  requestToMessage,
  startAndAsk,
} from "./session-work.ts";
import type { AgentProgram } from "./target.ts";

/** The time until the next mark, the session's own work, and the way back. */
const ARRIVAL_SECONDS = 660;

async function checkProgram(
  cli: RouterCli,
  caller: Caller,
  program: AgentProgram,
): Promise<readonly CheckRow[]> {
  const list = new CheckList("time", program.name);
  const turn = await list.run("a session is there to be woken", async () => {
    const value = await startAndAsk(
      cli,
      program,
      program.auto,
      "workspace-write",
      "You will get a request later. For now answer only with OK.",
    );
    return { value, observed: value.answer };
  });
  if (turn === undefined) {
    list.notRun(["a wake is delivered and acted on", "a schedule runs"], "no session");
    return list.rows;
  }
  const target = JSON.stringify({
    machineId: caller.address.machineId,
    sessionId: turn.session.sessionId,
  });
  const at = nextFiveMinuteMark();
  await list.run("a wake is delivered and acted on", async () => {
    const mark = newMark("wake");
    await cli.call([
      "wake",
      "send",
      "--target",
      target,
      "--delivery-mode",
      "auto",
      "--timing",
      JSON.stringify({ kind: "at", at: at.toISOString() }),
      "--expiry",
      '{"kind":"none"}',
      "--on-existing",
      "replace",
      "--text",
      requestToMessage(caller, mark),
    ]);
    const { answeredCount } = await withRouterToolApprovals(
      cli,
      { marks: [mark], sessionIds: [turn.session.sessionId] },
      () => messageArrives(cli, mark, ARRIVAL_SECONDS),
    );
    return {
      value: true,
      observed: withApprovalNote(`due ${at.toISOString()}, ${mark} arrived`, answeredCount),
    };
  });
  await list.run("a schedule runs", async () => {
    const mark = newMark("schedule");
    const due = nextFiveMinuteMark();
    const answer = await cli.call([
      "schedule",
      "create",
      "--target",
      target,
      "--thread-ownership",
      "existingSession",
      "--timing",
      JSON.stringify({
        kind: "cron",
        expression: `${due.getUTCMinutes()} ${due.getUTCHours()} * * *`,
        timezone: "UTC",
      }),
      "--ends-at",
      '{"kind":"none"}',
      "--instruction",
      requestToMessage(caller, mark),
    ]);
    const scheduleId = findString(answer, "scheduleId");
    if (scheduleId === undefined) throw new Error("the answer names no schedule");
    try {
      const { answeredCount } = await withRouterToolApprovals(
        cli,
        { marks: [mark], sessionIds: [turn.session.sessionId] },
        () => messageArrives(cli, mark, ARRIVAL_SECONDS),
      );
      return {
        value: true,
        observed: withApprovalNote(
          `due ${due.toISOString()}, ${mark} arrived; disabled`,
          answeredCount,
        ),
      };
    } finally {
      await cli.call(["schedule", "disable", "--schedule-id", scheduleId]);
    }
  });
  await list.run("it can be closed", async () => {
    await closeSession(cli, turn.session);
    return { value: true, observed: "closed" };
  });
  return list.rows;
}

/** Something set for later happens later, in a session that has nothing to do until then. */
export async function checkTime(cli: RouterCli, caller: Caller): Promise<readonly CheckRow[]> {
  const rows = await Promise.all(
    cli.target.programs.map((program) => checkProgram(cli, caller, program)),
  );
  return rows.flat();
}
