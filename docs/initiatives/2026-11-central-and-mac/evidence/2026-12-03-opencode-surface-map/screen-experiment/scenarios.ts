// Writes the scenario JSON files the experiment binary replays. Synthetic content only.
// Usage: bun tmp/2026-12-03-screen-events/scenarios.ts <absolute output folder>
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Obj = { [key: string]: Json };
const outDir = process.argv[2]!;
mkdirSync(outDir, { recursive: true });

const SESSION = "ses_exp0001";
const USER = "msg_0001_user";
const A1 = "msg_0002_asst";
const model = { id: "fixture", providerID: "fixture" };
const ev = (type: string, data: Obj = {}, extra: Obj = {}): Obj => ({ event: { type, data, ...extra } });
const capture = (label: string, delay?: number): Obj => (delay === undefined ? { capture: label } : { capture: label, delay });
const userMessage = (id = USER, text = "Run the example checks on src/example.ts"): Obj => ({
  id,
  type: "user",
  text,
  time: { created: "$T-120000" },
});
const tokens = { input: 2500, output: 500, reasoning: 100, cache: { read: 1000, write: 0 } };

// ---- Tool catalogue used by S1 (events) and S2 (message page) ----------------------------------
const examplePatch = [
  "Index: src/example.ts",
  "===================================================================",
  "--- src/example.ts",
  "+++ src/example.ts",
  "@@ -1,3 +1,3 @@",
  " export function greet() {",
  '-  return "hi"',
  '+  return "hello"',
  " }",
  "",
].join("\n");
const addedPatch = [
  "Index: src/example-two.ts",
  "===================================================================",
  "--- src/example-two.ts",
  "+++ src/example-two.ts",
  "@@ -0,0 +1,1 @@",
  "+export const two = 2",
  "",
].join("\n");
const todos = [
  { content: "Write the example module", status: "completed" },
  { content: "Run the example checks", status: "in_progress" },
  { content: "Summarise the result", status: "pending" },
];
interface ToolCase {
  id: string;
  name: string;
  input: Obj;
  content: Json[];
  metadata: Obj;
}
const tools: ToolCase[] = [
  {
    id: "call_shell_1",
    name: "shell",
    input: { command: "echo hello", workdir: "src", description: "Print a greeting" },
    content: [
      { type: "text", text: "hello" },
      { type: "text", text: "Exit code: 2" },
    ],
    metadata: { status: "exited", truncated: false, exit: 2 },
  },
  {
    id: "call_patch_1",
    name: "apply_patch",
    input: {
      patchText:
        '*** Begin Patch\n*** Update File: src/example.ts\n@@\n-  return "hi"\n+  return "hello"\n*** Add File: src/example-two.ts\n+export const two = 2\n*** End Patch',
    },
    content: [{ type: "text", text: "Success. Updated the following files:\nM src/example.ts\nA src/example-two.ts" }],
    metadata: {
      files: [
        { file: "src/example.ts", patch: examplePatch, status: "modified", additions: 1, deletions: 1 },
        { file: "src/example-two.ts", patch: addedPatch, status: "added", additions: 1, deletions: 0 },
      ],
    },
  },
  {
    id: "call_read_1",
    name: "read",
    input: { path: "src/example.ts", offset: 1, limit: 40 },
    content: [{ type: "text", text: '1: export function greet() {\n2:   return "hello"\n3: }' }],
    metadata: { truncated: false, loaded: ["src/AGENTS.md"] },
  },
  {
    id: "call_grep_1",
    name: "grep",
    input: { pattern: "greet", path: "src" },
    content: [{ type: "text", text: "src/example.ts:1: export function greet() {" }],
    metadata: { matches: 3, truncated: false },
  },
  {
    id: "call_glob_1",
    name: "glob",
    input: { pattern: "src/**/*.ts" },
    content: [{ type: "text", text: "src/example.ts\nsrc/example-two.ts" }],
    metadata: { count: 2, truncated: false },
  },
  {
    id: "call_fetch_1",
    name: "webfetch",
    input: { url: "https://example.com/docs", format: "markdown" },
    content: [{ type: "text", text: "# Example docs" }],
    metadata: { contentType: "text/markdown" },
  },
  {
    id: "call_todo_1",
    name: "todowrite",
    input: { todos },
    content: [{ type: "text", text: "3 todos" }],
    metadata: { todos },
  },
  {
    id: "call_agent_1",
    name: "subagent",
    input: { description: "Explore the example module", agent: "explore", prompt: "Look at src" },
    content: [{ type: "text", text: "The example module exports greet()." }],
    metadata: { sessionID: "ses_exp_child01", status: "completed" },
  },
  {
    id: "call_custom_1",
    name: "custom_probe",
    input: { target: "src/example.ts", depth: 2 },
    content: [{ type: "text", text: "probe ok" }],
    metadata: {},
  },
];

const toolEvents = (assistant: string, tool: ToolCase, midCapture?: string): Obj[] => [
  ev("session.tool.input.started", { assistantMessageID: assistant, id: tool.id, name: tool.name }),
  ev("session.tool.called", { assistantMessageID: assistant, id: tool.id, input: tool.input, executed: false }),
  ...(midCapture ? [capture(midCapture)] : []),
  ev("session.tool.success", {
    assistantMessageID: assistant,
    id: tool.id,
    content: tool.content,
    metadata: tool.metadata,
    executed: false,
  }),
];
const textEvents = (assistant: string, chunks: string[]): Obj[] => [
  ev("session.text.started", { assistantMessageID: assistant, ordinal: 0 }),
  ...chunks.map((delta) => ev("session.text.delta", { assistantMessageID: assistant, ordinal: 0, delta })),
  ev("session.text.ended", { assistantMessageID: assistant, ordinal: 0, text: chunks.join("") }),
];
const stepStarted = (assistant: string): Obj =>
  ev("session.step.started", { assistantMessageID: assistant, agent: "fixture", model, started: "$T" });
const scrollCaptures = (prefix: string, pages: number): Obj[] => {
  const steps: Obj[] = [];
  for (let page = 1; page <= pages; page++) steps.push({ keys: ["PageUp"] }, capture(`${prefix}-pageup-${page}`, 600));
  steps.push({ keys: ["End"] });
  return steps;
};

const write = (name: string, scenario: Obj): void => {
  writeFileSync(
    join(outDir, `${name}.json`),
    `${JSON.stringify({ ...scenario, name, sessionID: SESSION }, null, 2)}\n`,
  );
};

// ---- S1 live turn by events -----------------------------------------------------------------------
write("S1", {
  messages: [userMessage()],
  steps: [
    capture("00-initial"),
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Looking ", "at the ", "example module."]),
    ev("session.reasoning.started", { assistantMessageID: A1, ordinal: 0 }),
    ev("session.reasoning.delta", { assistantMessageID: A1, ordinal: 0, delta: "Thinking about which files to check." }),
    ev("session.reasoning.ended", { assistantMessageID: A1, ordinal: 0, text: "Thinking about which files to check." }),
    capture("01-text-and-reasoning"),
    ...tools.flatMap((tool, index) => toolEvents(A1, tool, index === 0 ? "02-mid-shell-running" : index === 1 ? "03-mid-patch-running" : undefined)),
    capture("04-tools-done-before-step-end"),
    ev("session.text.started", { assistantMessageID: A1, ordinal: 1 }),
    ev("session.text.ended", { assistantMessageID: A1, ordinal: 1, text: "All checks done." }),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0.0421, tokens }),
    ev("session.execution.succeeded"),
    capture("05-end"),
    ...scrollCaptures("06-end", 4),
    capture("07-final", 600),
  ],
});

const s1 = JSON.parse(require("node:fs").readFileSync(join(outDir, "S1.json"), "utf8"));
write("S1high", { ...s1, name: undefined, config: { session: { verbosity: "high" } } });
write("S1medium", { ...s1, name: undefined, config: { session: { verbosity: "medium" } } });

// Extra tool-view probes (high verbosity): aliases, edit/write, and patch/shell fallbacks.
const extraTools: ToolCase[] = [
  { id: "call_x_bash", name: "bash", input: { command: "echo alias" }, content: [{ type: "text", text: "alias output" }], metadata: { exit: 0 } },
  { id: "call_x_shellid", name: "shell", input: { command: "echo with-shellid" }, content: [{ type: "text", text: "content hidden by shellID?" }], metadata: { shellID: "sh_none", status: "exited", exit: 0 } },
  { id: "call_x_edit", name: "edit", input: { path: "src/example.ts", oldString: "hi", newString: "hello" }, content: [{ type: "text", text: "Edited" }], metadata: { files: [{ file: "src/example.ts", patch: examplePatch, status: "modified", additions: 1, deletions: 1 }] } },
  { id: "call_x_edit_nometa", name: "edit", input: { path: "src/other.ts" }, content: [{ type: "text", text: "Edited" }], metadata: {} },
  { id: "call_x_write", name: "write", input: { path: "src/new-file.ts", content: "export const created = true\n" }, content: [{ type: "text", text: "Wrote" }], metadata: {} },
  { id: "call_x_patch_applied", name: "patch", input: { patchText: "*** Begin Patch\n*** Update File: src/a.ts\n*** End Patch" }, content: [{ type: "text", text: "ok" }], metadata: { applied: [{ type: "update", resource: "src/a.ts" }] } },
  { id: "call_x_patch_bad", name: "apply_patch", input: { patchText: "*** Begin Patch\n*** Update File: src/b.ts\n*** End Patch" }, content: [{ type: "text", text: "ok" }], metadata: { files: [{ file: "src/b.ts", patch: examplePatch, status: "modified" }] } },
  { id: "call_x_task", name: "task", input: { description: "Alias check", subagent_type: "general" }, content: [{ type: "text", text: "done" }], metadata: {} },
];
write("S1extra", {
  messages: [userMessage()],
  config: { session: { verbosity: "high" } },
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Extra tool probes."]),
    ...extraTools.flatMap((tool) => toolEvents(A1, tool)),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0, tokens }),
    ev("session.execution.succeeded"),
    capture("end"),
    ...scrollCaptures("end", 4),
  ],
});

// ---- S2 same finished turn via the message page only -------------------------------------------
const completedAssistant = (id: string): Obj => ({
  id,
  type: "assistant",
  agent: "fixture",
  model,
  content: [
    { type: "text", text: "Looking at the example module." },
    { type: "reasoning", text: "Thinking about which files to check.", time: { created: "$T-100000", completed: "$T-99000" } },
    ...tools.map(
      (tool): Obj => ({
        type: "tool",
        id: tool.id,
        name: tool.name,
        executed: false,
        state: { status: "completed", input: tool.input, content: tool.content, metadata: tool.metadata },
        time: { created: "$T-98000", ran: "$T-97000", completed: "$T-96000" },
      }),
    ),
    { type: "text", text: "All checks done." },
  ],
  finish: "stop",
  cost: 0.0421,
  tokens,
  time: { created: "$T-100000", completed: "$T-90000" },
});
write("S2", {
  messages: [
    userMessage(),
    completedAssistant(A1),
    { id: "msg_0003_idle", type: "idle", outcome: "succeeded", time: { created: "$T-89000" } },
  ],
  steps: [capture("05-end", 1500), ...scrollCaptures("06-end", 4), capture("07-final", 600)],
});

const s2 = JSON.parse(require("node:fs").readFileSync(join(outDir, "S2.json"), "utf8"));
write("S2high", { ...s2, name: undefined, config: { session: { verbosity: "high" } } });
write("S2medium", { ...s2, name: undefined, config: { session: { verbosity: "medium" } } });

// ---- S3 negative controls -------------------------------------------------------------------------
const glob = tools[4]!;
write("S3abc", {
  messages: [userMessage()],
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Marker for case a."]),
    // (a) terminal tool event with no input.started / called
    ev("session.tool.success", {
      assistantMessageID: A1,
      id: "call_orphan_a",
      content: [{ type: "text", text: "orphan success" }],
      metadata: {},
      executed: false,
    }),
    capture("a-orphan-success"),
    // (b) events for an assistant that never had step.started
    ...textEvents("msg_0009_never", ["Text for an assistant that was never started."]),
    ...toolEvents("msg_0009_never", { ...glob, id: "call_never_b" }),
    capture("b-unknown-assistant"),
    // (c) text block, tool, then a second text block with text.ended but no text.started
    ...toolEvents(A1, glob),
    ev("session.text.ended", { assistantMessageID: A1, ordinal: 1, text: "Second block sent without text.started." }),
    capture("c-second-text-without-start"),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0, tokens }),
    ev("session.execution.succeeded"),
    capture("c-after-execution-end", 1500),
  ],
});
write("S3abcHigh", {
  ...JSON.parse(require("node:fs").readFileSync(join(outDir, "S3abc.json"), "utf8")),
  config: { session: { verbosity: "high" } },
});
write("S3d", {
  messages: [
    userMessage(),
    {
      id: A1,
      type: "assistant",
      agent: "fixture",
      model,
      content: [
        { type: "text", text: "Before the empty-content tool." },
        {
          type: "tool",
          id: "call_empty_d",
          name: "glob",
          state: { status: "completed", input: { pattern: "src/**/*.ts" }, content: [], metadata: { count: 2 } },
          time: { created: "$T-98000", completed: "$T-97000" },
        },
        {
          type: "tool",
          id: "call_empty_d2",
          name: "custom_probe",
          state: { status: "completed", input: { target: "src/example.ts" }, content: [], metadata: {} },
          time: { created: "$T-98000", completed: "$T-97000" },
        },
        { type: "text", text: "After the empty-content tool." },
      ],
      finish: "stop",
      time: { created: "$T-100000", completed: "$T-90000" },
    },
    { id: "msg_0003_idle", type: "idle", outcome: "succeeded", time: { created: "$T-89000" } },
  ],
  steps: [capture("d-page-empty-content", 1500)],
});
write("S3dHigh", {
  ...JSON.parse(require("node:fs").readFileSync(join(outDir, "S3d.json"), "utf8")),
  config: { session: { verbosity: "high" } },
});
const A2 = "msg_0004_asst";
write("S3e", {
  messages: [userMessage()],
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Before the bad event."]),
    capture("e-before"),
    { event: { id: "bad_0001", created: "$T", type: "session.synthetic", data: { sessionID: SESSION, text: "bad id", description: "Synthetic with bad id" } }, raw: true },
    { wait: 1000 },
    ev("session.text.started", { assistantMessageID: A1, ordinal: 1 }),
    ev("session.text.ended", { assistantMessageID: A1, ordinal: 1, text: "Update sent after the bad event." }),
    ev("session.synthetic", { text: "good synthetic", description: "Synthetic with a good id" }),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0, tokens }),
    ev("session.execution.succeeded"),
    stepStarted(A2),
    ...textEvents(A2, ["Second assistant after the bad event."]),
    capture("e-after", 1500),
  ],
});

// Same-batch variant: good events leave within the 10 ms client flush window of the bad one.
write("S3e2", {
  messages: [userMessage()],
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Before the bad event."]),
    capture("e2-before"),
    { event: { id: "bad_0002", created: "$T", type: "session.synthetic", data: { sessionID: SESSION, text: "bad id", description: "Synthetic with bad id" } }, raw: true, delay: 0 },
    { event: { type: "session.text.started", data: { assistantMessageID: A1, ordinal: 1 } }, delay: 0 },
    { event: { type: "session.text.ended", data: { assistantMessageID: A1, ordinal: 1, text: "Same-batch update after the bad event." } }, delay: 0 },
    { event: { type: "session.synthetic", data: { text: "good synthetic", description: "Same-batch synthetic with a good id" } }, delay: 0 },
    capture("e2-after-same-batch", 1500),
    ev("session.text.started", { assistantMessageID: A1, ordinal: 2 }),
    ev("session.text.ended", { assistantMessageID: A1, ordinal: 2, text: "Later update in its own batch." }),
    capture("e2-after-later-batch", 1000),
  ],
});

// Isolating variant: bad event alone, then single updates captured one at a time, then a turn boundary,
// then a control that needs no row rebuild (a new user row via inbox), then a scroll keypress.
write("S3e3", {
  messages: [userMessage()],
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Before the bad event."]),
    capture("e3-0-before"),
    { event: { id: "bad_0003", created: "$T", type: "session.synthetic", data: { sessionID: SESSION, text: "bad id", description: "Synthetic with bad id" } }, raw: true, delay: 0 },
    { wait: 1000 },
    ev("session.text.started", { assistantMessageID: A1, ordinal: 1 }),
    ev("session.text.ended", { assistantMessageID: A1, ordinal: 1, text: "Update one after the bad event." }),
    capture("e3-1-after-update-one", 1000),
    ev("session.tool.input.started", { assistantMessageID: A1, id: "call_glob_e3", name: "glob" }),
    ev("session.tool.called", { assistantMessageID: A1, id: "call_glob_e3", input: { pattern: "src/**/*.ts" }, executed: false }),
    capture("e3-2-after-tool-called", 1000),
    { keys: ["PageUp"] },
    { keys: ["End"] },
    capture("e3-3-after-scroll-keys", 800),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0, tokens }),
    ev("session.execution.succeeded"),
    capture("e3-4-after-execution-succeeded", 1500),
  ],
});

// S3e2 followed by a turn boundary and a new assistant: does the screen recover?
write("S3e4", {
  messages: [userMessage()],
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Before the bad event."]),
    { event: { id: "bad_0004", created: "$T", type: "session.synthetic", data: { sessionID: SESSION, text: "bad id", description: "Synthetic with bad id" } }, raw: true, delay: 0 },
    { event: { type: "session.text.started", data: { assistantMessageID: A1, ordinal: 1 } }, delay: 0 },
    { event: { type: "session.text.ended", data: { assistantMessageID: A1, ordinal: 1, text: "Same-batch update after the bad event." } }, delay: 300 },
    ev("session.text.started", { assistantMessageID: A1, ordinal: 2 }),
    ev("session.text.ended", { assistantMessageID: A1, ordinal: 2, text: "Later update in its own batch." }),
    capture("e4-1-after-later-batch", 1000),
    ev("session.synthetic", { text: "good synthetic", description: "Synthetic row in a later batch" }),
    capture("e4-2-after-synthetic", 1000),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0, tokens }),
    ev("session.execution.succeeded"),
    stepStarted(A2),
    ...textEvents(A2, ["Second assistant after the bad event."]),
    capture("e4-3-after-new-turn", 1500),
  ],
});

// Isolation: which same-batch follower matters for the S3e2 freeze?
const sameBatch = (name: string, followers: Obj[]): void =>
  write(name, {
    messages: [userMessage()],
    steps: [
      ev("session.execution.started"),
      stepStarted(A1),
      ...textEvents(A1, ["Before the bad event."]),
      { event: { id: `bad_${name}`, created: "$T", type: "session.synthetic", data: { sessionID: SESSION, text: "bad id", description: "Synthetic with bad id" } }, raw: true, delay: 0 },
      ...followers.map((event) => ({ event, delay: 0 })),
      { wait: 1000 },
      ev("session.text.started", { assistantMessageID: A1, ordinal: 2 }),
      ev("session.text.ended", { assistantMessageID: A1, ordinal: 2, text: "Later update in its own batch." }),
      capture("later", 1000),
      ev("session.synthetic", { text: "good synthetic", description: "Synthetic row in a later batch" }),
      capture("later-synthetic", 1000),
    ],
  });
sameBatch("S3e5", [
  { type: "session.text.started", data: { assistantMessageID: A1, ordinal: 1 } },
  { type: "session.text.ended", data: { assistantMessageID: A1, ordinal: 1, text: "Same-batch update." } },
]);
sameBatch("S3e6", [{ type: "session.synthetic", data: { text: "good synthetic", description: "Same-batch synthetic" } }]);

// ---- S4 failure and interruption ----------------------------------------------------------------------
const A3 = "msg_0006_asst";
const A4 = "msg_0008_asst";
const providerError = { type: "provider.error", message: "Provider returned 500: upstream unavailable", status: 500 };
write("S4", {
  messages: [userMessage()],
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Running a tool that will fail."]),
    ev("session.tool.input.started", { assistantMessageID: A1, id: "call_fail_1", name: "custom_probe" }),
    ev("session.tool.called", { assistantMessageID: A1, id: "call_fail_1", input: { target: "src/example.ts" }, executed: false }),
    ev("session.tool.failed", {
      assistantMessageID: A1,
      id: "call_fail_1",
      error: { type: "tool.error", message: "Probe failed: src/example.ts is not readable" },
      executed: false,
    }),
    ev("session.tool.input.started", { assistantMessageID: A1, id: "call_shell_int", name: "shell" }),
    ev("session.tool.called", { assistantMessageID: A1, id: "call_shell_int", input: { command: "sleep 30" }, executed: false }),
    ev("session.tool.failed", {
      assistantMessageID: A1,
      id: "call_shell_int",
      error: { type: "aborted", message: "Tool execution interrupted" },
      executed: false,
    }),
    ev("session.step.failed", { assistantMessageID: A1, error: { type: "aborted", message: "Step interrupted" } }),
    ev("session.execution.interrupted", { reason: "user" }),
    capture("1-tool-failed-and-interrupted"),
    ev("session.execution.started"),
    stepStarted(A3),
    ...textEvents(A3, ["Trying the provider again."]),
    ev("session.step.failed", { assistantMessageID: A3, error: providerError }),
    ev("session.execution.failed", { error: providerError }),
    capture("2-step-failed-same-execution-error"),
    ev("session.execution.started"),
    stepStarted(A4),
    ...textEvents(A4, ["Third attempt."]),
    ev("session.step.failed", { assistantMessageID: A4, error: { type: "provider.error", message: "Rate limited by provider" } }),
    ev("session.execution.failed", { error: { type: "execution.error", message: "Execution stopped after repeated failures" } }),
    capture("3-step-failed-different-execution-error"),
  ],
});

write("S4high", {
  ...JSON.parse(require("node:fs").readFileSync(join(outDir, "S4.json"), "utf8")),
  config: { session: { verbosity: "high" } },
});

// ---- S5 running state ----------------------------------------------------------------------------
write("S5a", {
  messages: [userMessage()],
  steps: [
    capture("0-idle-baseline"),
    ev("session.status", { status: { type: "busy" } }),
    capture("1-after-session-status-busy", 1500),
    ev("session.execution.started"),
    capture("2-after-execution-started", 1000),
    capture("3-after-execution-started-later", 2000),
    ev("session.execution.succeeded"),
    capture("4-after-execution-succeeded", 1000),
  ],
});
write("S5b", {
  messages: [userMessage()],
  active: { [SESSION]: { type: "running" } },
  steps: [capture("0-active-at-connect", 1000), capture("1-active-at-connect-later", 2000)],
});

// ---- S6 permission and form ----------------------------------------------------------------------
write("S6", {
  messages: [userMessage()],
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["I need to run a command."]),
    ev("session.tool.input.started", { assistantMessageID: A1, id: "call_shell_perm", name: "shell" }),
    ev("session.tool.called", {
      assistantMessageID: A1,
      id: "call_shell_perm",
      input: { command: "echo hello > src/example.txt", description: "Write a file" },
      executed: false,
    }),
    {
      event: {
        type: "permission.asked",
        data: {
          id: "per_exp0001",
          sessionID: SESSION,
          action: "shell",
          resources: ["echo hello > src/example.txt"],
          save: ["echo *"],
          source: { type: "tool", messageID: A1, id: "call_shell_perm" },
        },
      },
    },
    capture("1-permission-prompt"),
    { keys: ["Enter"] },
    { waitForRequest: { method: "POST", path: "/permission/.*/reply$" }, timeout: 5000 },
    capture("2-after-enter"),
    { event: { type: "permission.replied", data: { sessionID: SESSION, requestID: "per_exp0001", reply: "once" } } },
    capture("3-after-permission-replied"),
    ev("session.tool.success", {
      assistantMessageID: A1,
      id: "call_shell_perm",
      content: [{ type: "text", text: "(no output)" }],
      metadata: { status: "exited", truncated: false, exit: 0 },
      executed: false,
    }),
    {
      event: {
        type: "form.created",
        location: "$LOCATION",
        data: {
          form: {
            id: "frm_exp0001",
            sessionID: SESSION,
            title: "Choose a target",
            fields: [
              {
                key: "target",
                type: "string",
                title: "Which folder should I check?",
                required: true,
                options: [
                  { value: "src", label: "src", description: "Source folder" },
                  { value: "test", label: "test", description: "Test folder" },
                ],
              },
            ],
          },
        },
      },
    },
    capture("4-form-prompt"),
    { keys: ["Enter"] },
    { waitForRequest: { method: "POST", path: "/form/.*/reply$" }, timeout: 3000 },
    capture("5-after-first-enter"),
    { keys: ["Enter"] },
    { waitForRequest: { method: "POST", path: "/form/.*/reply$" }, timeout: 3000 },
    capture("6-after-second-enter"),
    { event: { type: "form.replied", data: { id: "frm_exp0001", sessionID: SESSION, answer: { target: "src" } } } },
    capture("7-after-form-replied"),
  ],
});

// ---- S7 reconnect ----------------------------------------------------------------------------
const readTool = tools[2]!;
const midTurnAssistant: Obj = {
  id: A1,
  type: "assistant",
  agent: "fixture",
  model,
  content: [
    { type: "text", text: "Part one of the answer." },
    {
      type: "tool",
      id: readTool.id,
      name: readTool.name,
      state: { status: "running", input: readTool.input, metadata: {} },
      time: { created: "$T-2000", ran: "$T-1500" },
    },
  ],
  time: { created: "$T-5000" },
};
const reconnectSteps = (variant: string): Obj[] => [
  ev("session.execution.started"),
  stepStarted(A1),
  ...textEvents(A1, ["Part one of the answer."]),
  ev("session.tool.input.started", { assistantMessageID: A1, id: readTool.id, name: readTool.name }),
  ev("session.tool.called", { assistantMessageID: A1, id: readTool.id, input: readTool.input, executed: false }),
  capture("1-before-close"),
  { setMessages: variant },
  { setActive: { [SESSION]: { type: "running" } } },
  { note: "closing SSE from shim side" },
  { closeStream: true },
  { waitForRequest: { method: "GET", path: "^/api/event$" }, timeout: 10000 },
  { wait: 2500 },
  capture("2-after-reconnect", 0),
  ev("session.tool.success", {
    assistantMessageID: A1,
    id: readTool.id,
    content: readTool.content,
    metadata: readTool.metadata,
    executed: false,
  }),
  ev("session.text.started", { assistantMessageID: A1, ordinal: 1 }),
  ev("session.text.ended", { assistantMessageID: A1, ordinal: 1, text: "Part two after reconnect." }),
  ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0, tokens }),
  ev("session.execution.succeeded"),
  capture("3-after-continue", 1500),
];
write("S7a", {
  messages: [userMessage()],
  messageSets: { withAssistant: [userMessage(), midTurnAssistant] },
  steps: reconnectSteps("withAssistant"),
});
write("S7b", {
  messages: [userMessage()],
  messageSets: { withoutAssistant: [userMessage()] },
  steps: reconnectSteps("withoutAssistant"),
});

// ---- S8 tool progress ----------------------------------------------------------------------------
write("S8", {
  messages: [userMessage()],
  shellOutput: { sh_exp0001: { output: "line 1 from shell output\nline 2 from shell output\n", cursor: 50, size: 50, truncated: false } },
  steps: [
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Running a long command."]),
    ev("session.tool.input.started", { assistantMessageID: A1, id: "call_shell_long", name: "shell" }),
    ev("session.tool.called", {
      assistantMessageID: A1,
      id: "call_shell_long",
      input: { command: "sleep 5 && echo done", description: "Long command" },
      executed: false,
    }),
    capture("1-running"),
    ev("session.tool.progress", { assistantMessageID: A1, id: "call_shell_long", metadata: { output: "partial line from progress", truncated: false } }),
    capture("2-progress-output-key"),
    ev("session.tool.progress", { assistantMessageID: A1, id: "call_shell_long", metadata: { shellID: "sh_exp0001", status: "running" } }),
    capture("3-progress-shellID", 2500),
    {
      event: {
        type: "shell.created",
        location: "$LOCATION",
        data: {
          info: {
            id: "sh_exp0001",
            status: "running",
            command: "sleep 5 && echo done",
            cwd: "$DIR",
            shell: "/bin/zsh",
            file: "$DIR/.shell-output.log",
            metadata: {},
            time: { started: "$T" },
          },
        },
      },
    },
    capture("4-after-shell-created", 2500),
    { event: { type: "shell.exited", location: "$LOCATION", data: { id: "sh_exp0001", exit: 0, status: "exited" } } },
    ev("session.tool.success", {
      assistantMessageID: A1,
      id: "call_shell_long",
      content: [{ type: "text", text: "done from final content" }],
      metadata: { shellID: "sh_exp0001", status: "exited", exit: 0, truncated: false },
      executed: false,
    }),
    capture("5-success-with-shellID", 1500),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0, tokens }),
    ev("session.execution.succeeded"),
    capture("6-end", 1500),
  ],
});

write("S8high", {
  ...JSON.parse(require("node:fs").readFileSync(join(outDir, "S8.json"), "utf8")),
  config: { session: { verbosity: "high" } },
});

// ---- S9 usage ------------------------------------------------------------------------------------
write("S9", {
  messages: [userMessage()],
  modelContext: 10000,
  steps: [
    capture("0-baseline"),
    ev("session.execution.started"),
    stepStarted(A1),
    ...textEvents(A1, ["Counting tokens."]),
    capture("1-before-step-ended"),
    ev("session.step.ended", { assistantMessageID: A1, finish: "stop", cost: 0.0421, tokens }),
    capture("2-after-step-ended"),
    ev("session.usage.updated", { cost: 1.23, tokens: { input: 5000, output: 900, reasoning: 0, cache: { read: 0, write: 0 } } }),
    capture("3-after-usage-updated"),
    ev("session.execution.succeeded"),
    capture("4-after-execution-succeeded", 1500),
  ],
});

// ---- S10 sending ---------------------------------------------------------------------------------
const A5 = "msg_0005_asst";
write("S10", {
  messages: [
    userMessage(),
    {
      id: A1,
      type: "assistant",
      agent: "fixture",
      model,
      content: [{ type: "text", text: "Earlier answer." }],
      finish: "stop",
      time: { created: "$T-100000", completed: "$T-90000" },
    },
    { id: "msg_0003_idle", type: "idle", outcome: "succeeded", time: { created: "$T-89000" } },
  ],
  steps: [
    capture("0-before-typing"),
    { text: "echo hello from the prompt" },
    capture("1-typed", 300),
    { keys: ["Enter"] },
    { waitForRequest: { method: "POST", path: "/prompt$" }, timeout: 5000 },
    capture("2-after-enter-before-echo"),
    ev("session.inbox.enqueued", {
      inboxID: "$PROMPT_ID",
      item: { type: "user", delivery: "$PROMPT_DELIVERY", payload: { text: "$PROMPT_TEXT" } },
    }),
    ev("session.inbox.delivered", { inboxID: "$PROMPT_ID" }),
    capture("3-after-enqueued-delivered"),
    ev("session.execution.started"),
    stepStarted(A5),
    ...textEvents(A5, ["Working on the prompt."]),
    capture("4-running"),
    { keys: ["Escape"] },
    capture("5-after-first-escape", 300),
    { keys: ["Escape"] },
    { waitForRequest: { method: "POST", path: "/interrupt$" }, timeout: 3000 },
    capture("6-after-second-escape"),
    ev("session.step.failed", { assistantMessageID: A5, error: { type: "aborted", message: "Step interrupted" } }),
    ev("session.execution.interrupted", { reason: "user" }),
    capture("7-after-interrupted"),
  ],
});

console.log(`wrote scenarios to ${outDir}`);
