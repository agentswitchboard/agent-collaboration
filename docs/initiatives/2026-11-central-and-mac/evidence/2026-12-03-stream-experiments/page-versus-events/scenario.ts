// The synthetic event sequence, in OpenCode's own event shape. Shared by the projector run and the client run.
// Every step is [event type, data without sessionID, optional envelope metadata]. Ids and times are fixed:
// event i (1-based) gets id evt_agree_<4 digits> and created = T0 + i * 1000.
export const sessionID = "ses_agree_0001";
export const T0 = 1_800_000_000_000;
export const A1 = "msg_agree_a1";
export const A2 = "msg_agree_a2";
export const U1 = "msg_agree_u1";
export const N1 = "msg_agree_n1";
const model = { id: "fixture", providerID: "fixture" };
const tokens = (n: number) => ({ input: 100 * n, output: 10 * n, reasoning: n, cache: { read: 7 * n, write: 3 * n } });
const shell = (status: "running" | "exited", exit?: number) => ({
  id: "sh_agree_0001",
  status,
  command: "printf filler",
  cwd: "/synthetic",
  shell: "/bin/sh",
  file: "/synthetic/sh_agree_0001.out",
  ...(exit === undefined ? {} : { exit }),
  metadata: {},
  time: { started: T0 + 500, ...(exit === undefined ? {} : { completed: T0 + 900 }) },
});

export type Step = readonly [type: string, data: Record<string, unknown>, label: string, metadata?: Record<string, unknown>];

const base: Step[] = [
  ["session.inbox.enqueued", { inboxID: U1, item: { type: "user", payload: { text: "prompt p0000001z p0000002z" }, delivery: "steer" } }, "user prompt enqueued"],
  ["session.execution.started", {}, "execution started"],
  ["session.inbox.delivered", { inboxID: U1 }, "user prompt delivered"],
  ["session.step.started", { assistantMessageID: A1, agent: "fixture", model, started: T0 + 3500 }, "step 1 started"],
  ["session.step.first-token", { assistantMessageID: A1 }, "step 1 first token"],
  ["session.reasoning.started", { assistantMessageID: A1, ordinal: 0 }, "reasoning started"],
  ["session.reasoning.delta", { assistantMessageID: A1, ordinal: 0, delta: "r0000001z " }, "reasoning delta 1"],
  ["session.reasoning.delta", { assistantMessageID: A1, ordinal: 0, delta: "r0000002z" }, "reasoning delta 2"],
  ["session.reasoning.ended", { assistantMessageID: A1, ordinal: 0, text: "r0000001z r0000002z" }, "reasoning ended"],
  ["session.text.started", { assistantMessageID: A1, ordinal: 1 }, "text block 1 started"],
  ["session.text.delta", { assistantMessageID: A1, ordinal: 1, delta: "s0000001z " }, "text 1 delta 1"],
  ["session.text.delta", { assistantMessageID: A1, ordinal: 1, delta: "s0000002z " }, "text 1 delta 2"],
  ["session.text.delta", { assistantMessageID: A1, ordinal: 1, delta: "s0000003z" }, "text 1 delta 3"],
  ["session.text.ended", { assistantMessageID: A1, ordinal: 1, text: "s0000001z s0000002z s0000003z" }, "text block 1 ended"],
  ["session.tool.input.started", { assistantMessageID: A1, id: "call_agree_1", name: "read" }, "tool 1 input started"],
  ["session.tool.input.delta", { assistantMessageID: A1, id: "call_agree_1", delta: '{"filePath":' }, "tool 1 input delta 1"],
  ["session.tool.input.delta", { assistantMessageID: A1, id: "call_agree_1", delta: '"filler-a.txt"}' }, "tool 1 input delta 2"],
  ["session.tool.input.ended", { assistantMessageID: A1, id: "call_agree_1", text: '{"filePath":"filler-a.txt"}' }, "tool 1 input ended"],
  ["session.tool.called", { assistantMessageID: A1, id: "call_agree_1", input: { filePath: "filler-a.txt" }, executed: false }, "tool 1 called"],
  ["session.tool.progress", { assistantMessageID: A1, id: "call_agree_1", metadata: { progress: "g0000001z" } }, "tool 1 progress"],
  ["session.tool.success", { assistantMessageID: A1, id: "call_agree_1", content: [{ type: "text", text: "o0000001z o0000002z" }], metadata: { lines: 2 }, executed: true }, "tool 1 success"],
  ["session.text.started", { assistantMessageID: A1, ordinal: 2 }, "text block 2 started"],
  ["session.text.delta", { assistantMessageID: A1, ordinal: 2, delta: "s0000004z " }, "text 2 delta 1"],
  ["session.text.delta", { assistantMessageID: A1, ordinal: 2, delta: "s0000005z" }, "text 2 delta 2"],
  ["session.text.ended", { assistantMessageID: A1, ordinal: 2, text: "s0000004z s0000005z" }, "text block 2 ended"],
  ["session.step.streamed", { assistantMessageID: A1 }, "step 1 streamed"],
  ["session.step.ended", { assistantMessageID: A1, finish: "tool-calls", rawFinish: "tool_use", cost: 0.0125, tokens: tokens(1) }, "step 1 ended"],
  ["session.step.started", { assistantMessageID: A2, agent: "fixture", model, started: T0 + 27500 }, "step 2 started"],
  ["session.tool.input.started", { assistantMessageID: A2, id: "call_agree_2", name: "read" }, "tool 2 input started"],
  ["session.tool.input.ended", { assistantMessageID: A2, id: "call_agree_2", text: '{"filePath":"filler-b.txt"}' }, "tool 2 input ended"],
  ["session.tool.called", { assistantMessageID: A2, id: "call_agree_2", input: { filePath: "filler-b.txt" }, executed: false }, "tool 2 called"],
  ["session.tool.failed", { assistantMessageID: A2, id: "call_agree_2", error: { type: "unknown", message: "synthetic failure f0000001z" }, executed: true }, "tool 2 failed"],
  ["session.text.started", { assistantMessageID: A2, ordinal: 1 }, "text block 3 started"],
  ["session.text.delta", { assistantMessageID: A2, ordinal: 1, delta: "s0000006z" }, "text 3 delta 1"],
  ["session.text.ended", { assistantMessageID: A2, ordinal: 1, text: "s0000006z s0000007z" }, "text block 3 ended"],
  ["session.step.ended", { assistantMessageID: A2, finish: "stop", cost: 0.025, tokens: tokens(2) }, "step 2 ended"],
  ["session.synthetic", { text: "notice n0000001z", description: "synthetic notice", metadata: { source: "agreement-experiment" } }, "synthetic notice"],
  ["session.shell.started", { shell: shell("running") }, "shell started"],
  ["session.shell.ended", { shell: shell("exited", 0), output: { output: "filler\n", cursor: 7, size: 7, truncated: false } }, "shell ended"],
  ["session.execution.succeeded", {}, "execution succeeded"],
];

// The same turn with the optional fields OpenCode's events can carry, plus the kinds the base turn lacks.
const withData = (step: Step, extra: Record<string, unknown>, metadata?: Record<string, unknown>): Step => [
  step[0],
  { ...step[1], ...extra },
  step[2] + " (+optional fields)",
  metadata,
];
const U2 = "msg_agree_u2";
const rich: Step[] = [
  ["session.agent.selected", { agent: "fixture-b" }, "agent selected"],
  ["session.model.selected", { model: { id: "fixture-b", providerID: "fixture" } }, "model selected"],
  ...base.flatMap((step): Step[] => {
    const [type, data, label] = step;
    if (label === "step 1 started") return [withData(step, { snapshot: "snap_agree_a" }, { trace: "m-step" })];
    if (label === "reasoning started") return [withData(step, { native: { signature: "sig-a" } })];
    if (label === "reasoning ended") return [withData(step, { native: { signature: "sig-b" } })];
    if (label === "text block 1 ended") return [withData(step, { native: { textID: "native-text" } })];
    if (label === "tool 1 called") return [withData(step, { native: { callID: "native-call" } })];
    if (label === "tool 1 success") return [withData(step, { native: { resultID: "native-result" } })];
    if (label === "step 1 ended")
      return [
        withData(step, { snapshot: "snap_agree_b", files: ["filler-a.txt"], native: { responseID: "native-step" } }),
        ["session.inbox.enqueued", { inboxID: U2, item: { type: "user", payload: { text: "queued q0000001z" }, delivery: "queue" } }, "second prompt enqueued (queue)"],
        ["session.inbox.delivery.changed", { inboxID: U2, delivery: "steer" }, "second prompt changed to steer"],
        ["session.inbox.cancelled", { inboxID: U2 }, "second prompt cancelled"],
        ["session.skill.activated", { id: "skill_agree", name: "filler-skill", text: "skill text k0000001z" }, "skill activated"],
      ];
    if (label === "tool 2 failed") return [withData(step, { content: [{ type: "text", text: "partial o0000003z" }], metadata: { lines: 1 } })];
    if (label === "synthetic notice")
      return [
        withData(step, {}, { trace: "m-notice" }),
        ["session.inbox.enqueued", { inboxID: N1, item: { type: "synthetic", payload: { text: "inbox notice n0000002z", description: "queued notice" }, delivery: "steer" } }, "synthetic inbox item enqueued"],
        ["session.inbox.delivered", { inboxID: N1 }, "synthetic inbox item delivered"],
      ];
    if (label === "shell started") return [withData(step, { shell: { ...(data.shell as object), metadata: { background: true } } }, { trace: "m-shell" })];
    if (label === "execution succeeded") return [withData(step, {}, { trace: "m-idle" })];
    return [step];
  }),
];

export const scenarios: Record<string, Step[]> = { base, rich };

export const eventID = (index: number): string => `evt_agree_${String(index + 1).padStart(4, "0")}`;
export const eventTime = (index: number): number => T0 + (index + 1) * 1000;
