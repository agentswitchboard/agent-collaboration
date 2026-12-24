// Scripted frames in the shapes the ACP gate records, with the option IDs, categories and
// after-load reset of the recorded agy session. No agent runs here.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { WireEntry } from "../../providers/acp/session-control-stdio-gate.ts";
import { restoredSelection } from "./restored-selection-oracle.ts";

const SESSION = "antigravity-session";
const SAVED = { model: "gemini-4-neon", effort: "low" };

type Frame = NonNullable<WireEntry["frame"]>;
type Step = Pick<WireEntry, "direction" | "method"> &
  Partial<Pick<WireEntry, "sessionId" | "disposition">> & {
    readonly frame: Omit<Frame, "jsonrpc">;
  };

function wire(steps: readonly Step[]): WireEntry[] {
  return steps.map((step, sequence) => ({
    connection: "agy",
    monotonicMs: sequence,
    sessionId: SESSION,
    disposition: "forwarded",
    ...step,
    sequence,
    frame: { jsonrpc: "2.0", ...step.frame },
  }));
}
const reported = (model: string, effort: string): Readonly<Record<string, unknown>> => ({
  configOptions: [
    { id: "model", category: "model", currentValue: model },
    { id: "thought_level", category: "thought_level", currentValue: effort },
    { id: "mode", category: "mode", currentValue: "auto" },
  ],
});
const load: Step = { direction: "hostToAgent", method: "session/load", frame: { id: 1 } };
const loaded: Step = {
  direction: "agentToHost",
  method: "session/load",
  frame: { id: 1, result: reported("gemini-4-neon", "high") },
};
const set = (id: number, configId: string, value: string): Step => ({
  direction: "hostToAgent",
  method: "session/set_config_option",
  frame: { id, method: "session/set_config_option", params: { configId, value } },
});
const accepted = (id: number, model: string, effort: string): Step => ({
  direction: "agentToHost",
  method: "session/set_config_option",
  frame: { id, result: reported(model, effort) },
});
const prompt: Step = {
  direction: "hostToAgent",
  method: "session/prompt",
  frame: { id: 9, method: "session/prompt" },
};
const modelSet = [set(2, "model", "gemini-4-neon"), accepted(2, "gemini-4-neon", "high")];
const effortSet = [set(3, "thought_level", "low"), accepted(3, "gemini-4-neon", "low")];

test("a load followed by confirmed model and effort setters is a re-applied selection", () => {
  assert.deepEqual(
    restoredSelection(wire([load, loaded, ...modelSet, ...effortSet, prompt]), SESSION, SAVED),
    {
      kind: "reapplied",
      load: 0,
      loadedModel: "gemini-4-neon",
      loadedEffort: "high",
      modelSet: 2,
      effortSet: 4,
    },
  );
});

const refused: Step = {
  direction: "agentToHost",
  method: "session/set_config_option",
  frame: { id: 3, error: { code: -32602, message: "invalid value" } },
};
const drifted: Step = {
  direction: "agentToHost",
  method: "session/update",
  frame: {
    method: "session/update",
    params: {
      update: { sessionUpdate: "config_option_update", ...reported("gemini-4-neon", "high") },
    },
  },
};

for (const [wrong, steps, reason] of [
  ["nothing re-applied, though Neon reads back", [load, loaded, prompt], /no model setter/],
  ["only the model re-applied", [load, loaded, ...modelSet, prompt], /no thought_level setter/],
  ["only the effort re-applied", [load, loaded, ...effortSet, prompt], /no model setter/],
  [
    "the default effort sent instead of the saved one",
    [
      load,
      loaded,
      ...modelSet,
      set(3, "thought_level", "high"),
      accepted(3, "gemini-4-neon", "high"),
    ],
    /did not carry the saved value low/,
  ],
  [
    "the effort sent before the model",
    [
      load,
      loaded,
      ...effortSet,
      set(2, "model", "gemini-4-neon"),
      accepted(2, "gemini-4-neon", "low"),
    ],
    /model was set after the effort/,
  ],
  [
    "a setter sent after the next prompt",
    [load, loaded, ...modelSet, prompt, ...effortSet],
    /no thought_level setter/,
  ],
  [
    "a setter the agent refused",
    [load, loaded, ...modelSet, set(3, "thought_level", "low"), refused],
    /did not accept/,
  ],
  [
    "a setter still unanswered at the next prompt",
    [
      load,
      loaded,
      ...modelSet,
      set(3, "thought_level", "low"),
      prompt,
      accepted(3, "gemini-4-neon", "low"),
    ],
    /did not accept/,
  ],
  [
    "an effort the agent changed back afterwards",
    [load, loaded, ...modelSet, ...effortSet, drifted, prompt],
    /did not end on thought_level low/,
  ],
  [
    "a setter for another Session",
    [
      load,
      loaded,
      ...modelSet,
      ...effortSet.map((step): Step => ({ ...step, sessionId: "another-session" })),
    ],
    /no thought_level setter/,
  ],
  ["no load at all", [...modelSet, ...effortSet, prompt], /loaded 0 times/],
  ["a load that failed", [load, { ...loaded, frame: { id: 1, error: {} } }], /no successful reply/],
] as const) {
  test(`refuses ${wrong}`, () => {
    const result = restoredSelection(wire(steps), SESSION, SAVED);
    assert.equal(result.kind, "problem");
    assert.match(result.kind === "problem" ? result.reason : "", reason);
  });
}
