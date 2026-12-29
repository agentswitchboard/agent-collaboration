import assert from "node:assert/strict";
import { field } from "../exact-json.ts";
import { requestParameters, requireArgument, writeReceipt } from "./acp-stdio.ts";
import { AcpExchange } from "./acp-exchange.ts";
import { fileAppears, startReleaseBarrier } from "./release-barrier.ts";

// The "send-race" scenario answers every request instead of following a
// script, records every frame it reads to <receipt> (argv 3), and changes the
// turn only at the points its behaviours name, so a test can force a send
// race. The first prompt's turn runs until the file <receipt>.release exists;
// a steer is injected while a turn runs and answered promptRequired otherwise;
// later prompts end at once; session/cancel ends a running turn as cancelled.
//
// argv after the receipt, any order:
//   no-steering: initialize does not advertise steering.
//   first-steer-ends-turn: the first steer ends the running turn first, then
//     is answered promptRequired.
//   first-steer-unknown: the first steer ends the running turn first, then is
//     answered with an outcome no client knows.
//   first-steer-before-turn-end: the first steer is answered promptRequired,
//     as by an agent whose turn ended, while the turn's own end still waits
//     for <receipt>.release.
//   second-steer-unknown: the second steer is answered with an outcome no
//     client knows, while the running turn keeps running.
//   hold-effort-change: sessions offer an effort setting, and a change to it
//     is answered only when the file <receipt>.setting-release exists.
//   first-turn-ends-max-tokens: the first prompt's turn, when <receipt>.release
//     ends it, ends with the stop reason max_tokens instead of end_turn, so a
//     test can tell that turn's end from any later turn's.
//   hold-each-prompt: instead of the first prompt only, every prompt's turn
//     runs until the file <receipt>.release-<n> exists, where n counts prompts
//     from 1; a steer is injected into the latest held turn while it runs.
//   replay-on-load: initialize advertises session/load, and a load replays one
//     old turn of the named session (a user message and its answer) before it
//     is answered.
//   resumes: initialize advertises session/resume, which is answered at once.
//   first-effort-change-unconfirmed: sessions offer an effort setting; the
//     first change to it is answered without any options, so nobody knows its
//     effort, and later changes apply at once.
//   own-turns: the agent also works by itself, as Claude does when a command it
//     moved to the background ends. When <receipt>.own-turn-<n> exists it sends
//     what is no work (a result of nothing, a plan, a title, commands, a late
//     change of an old tool) and then "own answer <n>"; when
//     <receipt>.own-turn-end-<n> exists it sends the result of that work. When
//     <receipt>.own-turn-exit exists the agent's process ends.
const sendRaceBehaviourNames = [
  "no-steering",
  "cursor-login",
  "first-steer-ends-turn",
  "first-steer-unknown",
  "first-steer-before-turn-end",
  "second-steer-unknown",
  "hold-effort-change",
  "first-turn-ends-max-tokens",
  "hold-each-prompt",
  "replay-on-load",
  "resumes",
  "first-effort-change-unconfirmed",
  "own-turns",
] as const;
type SendRaceBehaviour = (typeof sendRaceBehaviourNames)[number];

function sendRaceBehaviours(names: readonly string[]): ReadonlySet<SendRaceBehaviour> {
  const behaviours = new Set<SendRaceBehaviour>();
  for (const name of names) {
    const known = sendRaceBehaviourNames.find((candidate) => candidate === name);
    if (known === undefined) throw new Error(`unknown send-race behaviour ${name}`);
    behaviours.add(known);
  }
  return behaviours;
}

/** How the first prompt's turn ends once <receipt>.release exists. */
function releasedStopReason(behaviours: ReadonlySet<SendRaceBehaviour>): string {
  return behaviours.has("first-turn-ends-max-tokens") ? "max_tokens" : "end_turn";
}

function effortOptions(current: string): Record<string, unknown>[] {
  return [
    {
      id: "effort",
      name: "effort",
      category: "thought_level",
      type: "select",
      currentValue: current,
      options: ["medium", "high"].map((value) => ({ value, name: value })),
    },
  ];
}

function methodNotFound(agent: AcpExchange, request: Record<string, unknown>): void {
  if (request.id !== undefined)
    agent.send({
      jsonrpc: "2.0",
      id: request.id,
      error: { code: -32601n, message: "method not found" },
    });
}

/** replay-on-load: replays one old turn of the loaded session, then answers. */
function replayOldTurn(agent: AcpExchange, request: Record<string, unknown>): void {
  const sessionId = String(requestParameters(request).sessionId);
  for (const [sessionUpdate, text] of [
    ["user_message_chunk", "an old question"],
    ["agent_message_chunk", "an old answer"],
  ])
    agent.update({ sessionUpdate, content: { type: "text", text } }, sessionId);
  agent.respond(request, {});
}

/** What claude-agent-acp sends with the result of work that no prompt asked for. */
const ownWorkResult = {
  sessionUpdate: "usage_update",
  used: 1000,
  size: 200000,
  cost: { amount: 0.01, currency: "USD" },
  _meta: { "_claude/origin": { kind: "task-notification" } },
};

/** own-turns: works by itself each time a test lets it. */
async function workByItself(agent: AcpExchange, receiptPath: string): Promise<void> {
  void fileAppears(`${receiptPath}.own-turn-exit`).then((): never => process.exit(1));
  for (let turn = 1; ; turn += 1) {
    await fileAppears(`${receiptPath}.own-turn-${turn}`);
    agent.update(ownWorkResult);
    agent.update({ sessionUpdate: "plan", entries: [] });
    agent.update({ sessionUpdate: "session_info_update", title: "A title" });
    agent.update({ sessionUpdate: "available_commands_update", availableCommands: [] });
    agent.update({
      sessionUpdate: "tool_call_update",
      toolCallId: "tool-of-an-older-turn",
      status: "completed",
    });
    agent.update({
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: `own answer ${turn}` },
    });
    await fileAppears(`${receiptPath}.own-turn-end-${turn}`);
    agent.update(ownWorkResult);
  }
}

/** Answers a load or a resume as the behaviours say. */
function restoreSession(
  agent: AcpExchange,
  request: Record<string, unknown>,
  behaviours: ReadonlySet<SendRaceBehaviour>,
): void {
  if (request.method === "session/load" && behaviours.has("replay-on-load"))
    replayOldTurn(agent, request);
  else if (request.method === "session/resume" && behaviours.has("resumes"))
    agent.respond(request, {});
  else methodNotFound(agent, request);
}

/** The session effort, and how many changes to it the agent has answered. */
class EffortSetting {
  value = "medium";
  private changes = 0;

  /** Answers one change: held, unconfirmed or applied as the behaviours say. */
  async change(
    behaviours: ReadonlySet<SendRaceBehaviour>,
    receiptPath: string,
    value: string,
  ): Promise<void> {
    if (behaviours.has("hold-effort-change")) {
      await fileAppears(`${receiptPath}.setting-release`);
      this.value = value;
    } else if (behaviours.has("first-effort-change-unconfirmed")) {
      this.changes += 1;
      if (this.changes > 1) this.value = value;
    }
  }

  /** The reply to a change; one that was not applied leaves the options out. */
  answer({ configId, value }: ReturnType<typeof requestParameters>): object {
    const unconfirmed = configId === "effort" && this.value !== String(value);
    return unconfirmed ? {} : { configOptions: effortOptions(this.value) };
  }
}

async function initializeSendRace(
  agent: AcpExchange,
  behaviours: ReadonlySet<SendRaceBehaviour>,
): Promise<void> {
  await agent.initialize("send-race-fixture", {
    ...(behaviours.has("cursor-login")
      ? { authMethods: [{ id: "cursor_login", name: "Cursor login" }] }
      : {}),
    agentCapabilities: {
      promptCapabilities: { image: true },
      ...(behaviours.has("replay-on-load") ? { loadSession: true } : {}),
      ...(behaviours.has("resumes") ? { sessionCapabilities: { resume: {} } } : {}),
    },
    ...(behaviours.has("no-steering") ? {} : { _meta: { steering: { supported: true } } }),
  });
  if (behaviours.has("cursor-login")) {
    const auth = await agent.read("authenticate");
    assert.equal(field(auth.params, "methodId"), "cursor_login");
    agent.respond(auth, {});
    agent.respond(await agent.read("cursor/list_available_models"), { models: [] });
  }
}

async function serveSendRace(receiptPath: string, names: readonly string[]): Promise<void> {
  startReleaseBarrier(receiptPath);
  const behaviours = sendRaceBehaviours(names);
  const frames: Record<string, unknown>[] = [];
  const agent = new AcpExchange((frame): void => {
    frames.push(frame);
    writeReceipt(receiptPath, frames);
  });
  await initializeSendRace(agent, behaviours);
  if (behaviours.has("own-turns")) void workByItself(agent, receiptPath);
  const offersEffort =
    behaviours.has("hold-effort-change") || behaviours.has("first-effort-change-unconfirmed");
  let sessions = 0;
  let prompts = 0;
  let steers = 0;
  const effort = new EffortSetting();
  /** The first prompt, while its turn runs. */
  let running: Record<string, unknown> | undefined;
  /** hold-each-prompt: the prompts whose turns still run. */
  const heldTurns = new Set<Record<string, unknown>>();
  /** The agent said its turn ended while the turn's own end is still held. */
  let saidEnded = false;
  const endRunning = (stopReason: string): void => {
    const ended = running;
    running = undefined;
    if (ended !== undefined) {
      heldTurns.delete(ended);
      agent.endTurn(ended, stopReason);
    }
  };
  for (;;) {
    const request = await agent.readRequest();
    if (request === undefined) break;
    switch (request.method) {
      case "session/new":
        sessions += 1;
        agent.respond(request, {
          sessionId: sessions === 1 ? "fixture-session" : `fixture-session-${sessions}`,
          ...(offersEffort ? { configOptions: effortOptions(effort.value) } : {}),
        });
        break;
      case "session/load":
      case "session/resume":
        restoreSession(agent, request, behaviours);
        break;
      case "session/prompt": {
        prompts += 1;
        if (behaviours.has("hold-each-prompt")) {
          const held = request;
          heldTurns.add(held);
          running = held;
          void fileAppears(`${receiptPath}.release-${prompts}`).then((): void => {
            if (!heldTurns.delete(held)) return;
            if (running === held) running = undefined;
            agent.endTurn(held);
          });
          break;
        }
        if (prompts !== 1) {
          agent.endTurn(request);
          break;
        }
        const first = request;
        running = first;
        void fileAppears(`${receiptPath}.release`).then((): void => {
          if (running === first) endRunning(releasedStopReason(behaviours));
        });
        break;
      }
      case "_session/steering":
        steers += 1;
        if (steers === 1 && behaviours.has("first-steer-ends-turn")) {
          endRunning("end_turn");
          agent.respond(request, { outcome: "promptRequired" });
        } else if (steers === 1 && behaviours.has("first-steer-unknown")) {
          endRunning("end_turn");
          agent.respond(request, { outcome: "notAnOutcome" });
        } else if (steers === 1 && behaviours.has("first-steer-before-turn-end")) {
          saidEnded = true;
          agent.respond(request, { outcome: "promptRequired" });
        } else if (steers === 2 && behaviours.has("second-steer-unknown"))
          agent.respond(request, { outcome: "notAnOutcome" });
        else
          agent.respond(request, {
            outcome: running === undefined || saidEnded ? "promptRequired" : "injected",
          });
        break;
      case "session/cancel":
        endRunning("cancelled");
        break;
      case "session/set_config_option": {
        const parameters = requestParameters(request);
        if (parameters.configId === "effort")
          await effort.change(behaviours, receiptPath, String(parameters.value));
        agent.respond(request, effort.answer(parameters));
        break;
      }
      default:
        methodNotFound(agent, request);
    }
  }
  agent.close();
}

const scenario = requireArgument(2);
if (scenario === "send-race") await serveSendRace(requireArgument(3), process.argv.slice(4));
else {
  const startedReceipt = scenario === "started" ? requireArgument(3) : undefined;
  if (startedReceipt !== undefined) startReleaseBarrier(startedReceipt);
  const agent = new AcpExchange(
    undefined,
    startedReceipt === undefined ? {} : { wireCapture: startedReceipt },
  );
  const name =
    scenario === "injected"
      ? "input-fixture"
      : scenario === "started"
        ? "started-steer-fixture"
        : "prompt-required-fixture";
  await agent.initialize(name, {
    agentCapabilities: { promptCapabilities: { image: true } },
    _meta: { steering: { supported: true } },
  });
  await agent.newSession();
  const prompt = await agent.read("session/prompt");
  if (startedReceipt !== undefined)
    agent.update({
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "old response" },
    });
  const steer = await agent.read("_session/steering");
  if (scenario === "required")
    assert.equal(field(steer, "params", "_meta", "steering", "idleBehavior"), "promptRequired");
  agent.respond(steer, {
    outcome:
      scenario === "injected"
        ? "injected"
        : scenario === "started"
          ? "startedNewTurn"
          : "promptRequired",
  });
  if (startedReceipt !== undefined) {
    await fileAppears(`${startedReceipt}.release-old`);
    agent.update({
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "new response" },
    });
    agent.endTurn(prompt, "max_tokens");
    await fileAppears(`${startedReceipt}.release-idle`);
    agent.send({
      jsonrpc: "2.0",
      method: "_session/state",
      params: { sessionId: "fixture-session", state: "idle" },
    });
    agent.update({
      sessionUpdate: "fixture_idle_witness",
      content: { type: "text", text: "after idle" },
    });
  } else agent.endTurn(prompt);
  if (scenario === "required") agent.endTurn(await agent.read("session/prompt"));
  await agent.drain();
  agent.close();
}
