import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import { RouterCli } from "./router-cli.ts";
import { askAgain, closeSessionArguments, finishedTurn, startAndAsk } from "./session-work.ts";

const program = { name: "Claude", endpoint: "claude-local", auto: {} };
const steered = {
  endpoint: { serviceId: "service", endpointId: program.endpoint },
  sessionId: "session",
};

function steerAnswer(detail: unknown = { kind: "providerSteered" }): unknown {
  const settlement = { target: steered, detail };
  return { kind: "completed", operationId: "op", target: steered, settlement };
}
const newTurn = steerAnswer({ kind: "providerSteerStartedTurn", turnId: "new" });
const request = "send the mark";
const start = { kind: "turnStarted", turnId: "active", inputId: "first" };
const accept = { ...start, kind: "inputAccepted", inputId: "second" };
const end = {
  kind: "turnEnded",
  turnId: "active",
  outcome: { kind: "ended", stop_reason: "endTurn" },
};
function message(text: string | null, itemId = "reply", kind = "agentMessage"): object {
  return { kind: "itemStarted", item: { itemId, kind: { kind }, text } };
}
const match = message(request, "user", "userMessage");
const snapshot = (afterSequence: number): unknown => ({
  kind: "snapshotEnd",
  cursor: { epoch: 7, afterSequence },
});
function events(...items: unknown[]): { sequence: number; event: unknown }[] {
  return items.map((event, index) => ({ sequence: index + 1, event }));
}
function page(records: unknown[], endReason = "deadlineReached"): string {
  const result = { events: records, endReason, epoch: 7, continuationGap: true };
  return `{"progress":true}\n${JSON.stringify(result)}\n`;
}
function observe(...pages: string[]): RouterCli {
  const cli = new RouterCli({
    name: "test",
    cli: "/unused",
    folder: "/fixture",
    workspaceId: "workspace",
    areaId: "area",
    programs: [program],
  });
  cli.call = () => Promise.resolve(steerAnswer());
  cli.text = () => {
    const next = pages.shift();
    assert.ok(next, "unexpected extra observation");
    return Promise.resolve(next);
  };
  return cli;
}
function mockClock(t: TestContext): (ms: number) => void {
  let now = 0;
  const advance = (ms: number): void => {
    now += ms;
  };
  t.mock.method(runtimeClock, "monotonicNow", (): number => now);
  t.mock.method(runtimeClock, "delay", (ms: number): Promise<void> => {
    advance(ms);
    return Promise.resolve();
  });
  return advance;
}

void test("providerSteered needs a real turn ending before it can return an answer", async (t) => {
  let now = 0;
  t.mock.method(runtimeClock, "monotonicNow", (): number => now);
  t.mock.method(runtimeClock, "delay", (ms: number): Promise<void> => {
    now += ms;
    return Promise.resolve();
  });
  const target = steered;
  const detail = { kind: "providerSteered", turnApprover: { humanId: "approver" } };
  const answer = { kind: "completed", operationId: "op", target, settlement: { target, detail } };
  assert.throws(() => finishedTurn(answer), /unexpected turn answer: completed/u);

  const cli = observe();
  cli.call = () => Promise.resolve(answer);
  const snapshot = { kind: "snapshotEnd", cursor: { epoch: 7, afterSequence: 0 } };
  const input = { turnId: "turn", inputId: "steer" };
  const item = { itemId: "reply", kind: { kind: "agentMessage" }, text: "sent" };
  const outcome = { kind: "ended", stop_reason: "endTurn" };
  const events = [
    snapshot,
    { sequence: 1, event: { kind: "inputAccepted", ...input } },
    { sequence: 2, event: { kind: "itemStarted", item } },
    { sequence: 3, event: { kind: "turnEnded", turnId: "turn", outcome } },
  ];
  const page = (events: unknown[]): string =>
    JSON.stringify({ events, endReason: "deadlineReached" });
  cli.text = () => Promise.resolve(page(events));
  assert.deepEqual(await askAgain(cli, target, "send", 1), { session: target, answer: "sent" });

  cli.text = () => Promise.resolve(page([snapshot]));
  await assert.rejects(
    askAgain(cli, target, "send", 1),
    /the steered turn did not finish within 1 s/u,
  );
});

void test("steers and incomplete provider prompts are never finished turns", async (t) => {
  mockClock(t);
  const missing = steerAnswer({ kind: "providerPrompt" });
  const invalid = steerAnswer({ kind: "providerSteerStartedTurn", turnId: "" });
  const unexpected = { message: "unexpected turn answer: completed" };
  for (const answer of [steerAnswer(), newTurn, missing])
    assert.throws(() => finishedTurn(answer), unexpected);
  for (const answer of [missing, invalid]) {
    const cli = observe();
    cli.call = () => Promise.resolve(answer);
    await assert.rejects(askAgain(cli, steered, request), unexpected);
  }
  const ordinary = observe();
  const detail = { kind: "providerPrompt", output: { text: "done" } };
  const settlement = { stopReason: "endTurn", detail };
  const calls = t.mock.method(ordinary, "call", () =>
    Promise.resolve({ kind: "completed", target: steered, settlement }),
  );
  assert.equal((await askAgain(ordinary, steered, request)).answer, "done");
  assert.equal(calls.mock.callCount(), 1);
});

void test("providerSteered pages past notice text and returns updated agent items", async (t) => {
  mockClock(t);
  const history = events(start, message("notice", "old"), accept, match);
  const large = { kind: "eventTooLarge", sequence: 5, itemId: null };
  const update = { ...message("sent"), kind: "itemUpdated" };
  const reply = [message("partial"), update, message(null), message("!", "suffix"), end];
  const live = reply.map((event, index) => ({ sequence: index + 6, event }));
  const cli = observe(page([...history, snapshot(4), large]), page(live));
  const reads = t.mock.method(cli, "text");
  const prompts = t.mock.method(cli, "call");
  assert.deepEqual(await askAgain(cli, steered, request, 8), { session: steered, answer: "sent!" });
  assert.equal(prompts.mock.callCount(), 1);
  assert.deepEqual(prompts.mock.calls[0]?.arguments[0].slice(-2), ["--timeout-seconds", "8"]);
  const attach = ["events", "observe", "--attach", "--endpoint", "claude-local"];
  const args = [...attach, "--session", "session", "--timeout-seconds"];
  const bounds = ["--max-events", "4096", "--max-bytes", "1048576"];
  assert.deepEqual(
    reads.mock.calls.map((entry) => entry.arguments),
    [
      [[...args, "1", ...bounds], 36],
      [[...args, "5", ...bounds, "--epoch", "7", "--after-sequence", "5"], 40],
    ],
  );
  assert.equal(runtimeClock.monotonicNow(), 1000);
});

const completed = events(start, match, message("yes"), accept, end);
void test("providerSteered accepts a snapshot ending with both steer signals", async (t) => {
  mockClock(t);
  const replay = observe(page([...completed, snapshot(5)]));
  assert.equal((await askAgain(replay, steered, request)).answer, "yes");
});

void test("an open snapshot turn can match on either signal", async (t) => {
  mockClock(t);
  for (const signal of [accept, match]) {
    const live = events(message("live"), end).map((item, i) => ({ ...item, sequence: i + 3 }));
    const cli = observe(page([...events(start, signal), snapshot(2), ...live]));
    assert.equal((await askAgain(cli, steered, request)).answer, "live");
  }
});

void test("providerSteerStartedTurn waits for its exact turn id", async (t) => {
  mockClock(t);
  const next = { ...start, turnId: "new" };
  const outcome = { kind: "ended", stop_reason: "completed" };
  const finish = { sequence: 8, event: { ...end, turnId: "new", outcome } };
  const first = page([...completed, { sequence: 6, event: next }, snapshot(6)]);
  const cli = observe(first, page([{ sequence: 7, event: message("right") }, finish]));
  cli.call = () => Promise.resolve({ prompt: newTurn });
  assert.equal((await askAgain(cli, steered, request)).answer, "right");
});

void test("resync discards the cursor and old turn before a live inputAccepted", async (t) => {
  mockClock(t);
  const old = page([...events(start, accept, message("stale")), snapshot(3)]);
  const reset = { kind: "resyncRequired" };
  const hub = { sequence: 4, event: { ...reset, replayEpoch: 8 } };
  const live = events({ ...accept, turnId: "new" }, message("fresh"), { ...end, turnId: "new" });
  for (const gap of [page([], reset.kind), page([reset]), page([hub])]) {
    const cli = observe(old, gap, page([snapshot(0), ...live]));
    const reads = t.mock.method(cli, "text");
    assert.equal((await askAgain(cli, steered, request)).answer, "fresh");
    assert.deepEqual(reads.mock.calls[2]?.arguments, reads.mock.calls[0]?.arguments);
  }
});

void test("empty, unrelated, unfinished and partially replayed turns time out", async (t) => {
  mockClock(t);
  const prior = [{ ...start, turnId: "prior" }, match, { ...end, turnId: "prior" }];
  const other = [start, accept, message("other", "user", "userMessage"), end];
  const timeout = { message: "the steered turn did not finish within 3 s" };
  for (const items of [[], [...prior, ...other], [start, accept, match]]) {
    const cli = observe(page([...events(...items), snapshot(items.length)]), page([]));
    const before = runtimeClock.monotonicNow();
    await assert.rejects(askAgain(cli, steered, request, 3), timeout);
    assert.equal(runtimeClock.monotonicNow() - before, 3000);
  }
  const history = page(events(start, accept), "resultLimitReached");
  const cli = observe(history, page([{ sequence: 3, event: end }, snapshot(3)]));
  await assert.rejects(askAgain(cli, steered, request, 3), timeout);
});

void test("lost, cancelled, unknown and disconnected steers fail immediately", async (t) => {
  mockClock(t);
  const active = [...events(start, accept, match), snapshot(3)];
  for (const [outcome, reason] of [
    [{ kind: "lost", reason: "providerTurnFailed" }, /providerTurnFailed/u],
    [{ kind: "ended", stop_reason: "cancelled" }, /cancelled/u],
    [{ kind: "ended", stop_reason: { unknown: "provider_idle" } }, /provider_idle/u],
  ] as const) {
    const cli = observe(page([...active, { sequence: 4, event: { ...end, outcome } }]));
    await assert.rejects(askAgain(cli, steered, request), reason);
  }
  const disconnect = page(active, "backendDisconnected");
  await assert.rejects(askAgain(observe(disconnect), steered, request), /disconnect/iu);
  const cli = observe(disconnect);
  const calls = t.mock.method(cli, "call");
  await assert.rejects(startAndAsk(cli, program, {}, "workspace-write", request), /disconnect/iu);
  assert.deepEqual(calls.mock.calls[1]?.arguments[0], closeSessionArguments(steered));
  assert.equal(runtimeClock.monotonicNow(), 0);
});

void test("a session turnApprover is metadata and cannot redirect the observation", async (t) => {
  mockClock(t);
  const turnApprover = { ...steered, sessionId: "approver" };
  const cli = observe(page([...completed, snapshot(5)]));
  cli.call = () => Promise.resolve(steerAnswer({ kind: "providerSteered", turnApprover }));
  const reads = t.mock.method(cli, "text");
  assert.deepEqual(await askAgain(cli, steered, request), { session: steered, answer: "yes" });
  const args = reads.mock.calls[0]?.arguments[0];
  assert.ok(args);
  assert.equal(args[args.indexOf("--session") + 1], steered.sessionId);
});

void test("repeated resync consumes the deadline even when the hub responds instantly", async (t) => {
  mockClock(t);
  const gap = page([], "resyncRequired");
  const cli = observe(gap, gap, gap);
  const reads = t.mock.method(cli, "text");
  await assert.rejects(askAgain(cli, steered, request, 3), {
    message: "the steered turn did not finish within 3 s",
  });
  assert.equal(reads.mock.callCount(), 3);
  assert.equal(runtimeClock.monotonicNow(), 3000);
});

void test("resync waits only for the unused part of a second", async (t) => {
  const advance = mockClock(t);
  const gap = page([{ kind: "resyncRequired" }]);
  const cli = observe(gap, gap, page([...completed, snapshot(5)]));
  const read = cli.text;
  const durations = [250, 1250, 0];
  cli.text = (args, timeout) => {
    advance(durations.shift() ?? 0);
    return read(args, timeout);
  };
  assert.equal((await askAgain(cli, steered, request)).answer, "yes");
  assert.equal(runtimeClock.monotonicNow(), 2250);
});

const limit = "resultLimitReached";
const firstPage = page([snapshot(2)], limit);
for (const [condition, pages] of [
  ["missing", [page([], limit)]],
  ["unchanged", [firstPage, page([snapshot(2)], limit)]],
  ["regressing", [firstPage, page([snapshot(1)], limit)]],
] as const) {
  void test(`resultLimitReached fails immediately when the cursor is ${condition}`, async (t) => {
    mockClock(t);
    const cli = observe(...pages);
    const reads = t.mock.method(cli, "text");
    await assert.rejects(askAgain(cli, steered, request), {
      message:
        "cannot continue observing the steered turn: resultLimitReached without cursor progress",
    });
    assert.equal(reads.mock.callCount(), pages.length);
    assert.equal(runtimeClock.monotonicNow(), 0);
  });
}

void test("a result limit can advance the cursor through successive history pages", async (t) => {
  mockClock(t);
  const cli = observe(
    page(completed.slice(0, 2), limit),
    page(completed.slice(2, 4), limit),
    page([...completed.slice(4), snapshot(5)]),
  );
  assert.equal((await askAgain(cli, steered, request)).answer, "yes");
  assert.equal(runtimeClock.monotonicNow(), 0);
});
