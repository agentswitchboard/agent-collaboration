import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { pbkdf2 } from "node:crypto";
import { isAbsolute } from "node:path";
import { AcpExchange } from "../../../../verification/fixtures/acp-exchange.ts";
import { field, textField } from "../../../../verification/exact-json.ts";
import {
  fileAppears,
  startReleaseBarrier,
} from "../../../../verification/fixtures/release-barrier.ts";
import { listenForHeldRelease } from "../../../../verification/fixtures/held-release-control.ts";
import { requireArgument } from "../../../../verification/fixtures/acp-stdio.ts";
const receipt = requireArgument(2);
const compactCase = process.argv[3] ?? "manual";
const autoFallback =
  compactCase === "claude-offers"
    ? "acceptEdits"
    : compactCase === "antigravity-offers"
      ? "default"
      : undefined;
const clientOffers = compactCase === "client-offers" || autoFallback !== undefined;
const dailyCommands = clientOffers || compactCase === "daily-commands";
const lifecycleProfile = compactCase === "lifecycle" || dailyCommands;
const primaryEnter = [
  "primary-enter",
  "primary-enter-select",
  "primary-enter-select-offered",
].includes(compactCase);
// Host fixtures explicitly select Cursor authentication; direct runtime behaviors retain theirs.
const authenticationMethod = process.argv[4] === undefined ? undefined : requireArgument(4);
if (authenticationMethod !== undefined && authenticationMethod !== "cursor_login")
  throw new Error("unsupported fixture authentication method");
const requiresConnectionAuthentication = authenticationMethod !== undefined;
// Optional private release socket: all controllers name the held Session owner.
const releaseSocket = process.argv[5] === undefined ? undefined : requireArgument(5);
if (releaseSocket !== undefined && !isAbsolute(releaseSocket))
  throw new Error("release socket must be absolute");
writeFileSync(receipt, "");
const workFramesProfile = compactCase === "work-frames";
const agent = new AcpExchange(
  undefined,
  workFramesProfile ? { wireCapture: `${receipt}.frames` } : {},
);
await agent.initialize("behavior-fixture", {
  agentCapabilities: {
    loadSession: true,
    ...(lifecycleProfile ? { sessionCapabilities: { resume: {}, close: {} } } : {}),
    ...(process.env.BEHAVIOR_MCP_HTTP === "1" ? { mcpCapabilities: { http: true } } : {}),
    ...(dailyCommands
      ? {
          mcpCapabilities: { http: true },
          sessionCapabilities: { resume: {}, close: {}, fork: {}, additionalDirectories: {} },
        }
      : {}),
    promptCapabilities: {
      image: true,
      ...(clientOffers && compactCase !== "claude-offers" ? { embeddedContext: true } : {}),
      ...(workFramesProfile ? { audio: true, embeddedContext: true } : {}),
    },
    _meta: { steering: { supported: true } },
  },
  ...(requiresConnectionAuthentication
    ? { authMethods: [{ id: "cursor_login", name: "Cursor login" }] }
    : {}),
});
if (requiresConnectionAuthentication) {
  const authentication = await agent.read("authenticate");
  if (field(authentication.params, "methodId") !== "cursor_login")
    throw new Error("unexpected initialization authentication method");
  agent.respond(authentication, {});
}
let sequence = 0;
let held: Record<string, unknown> | undefined;
/** Checks a large image byte by byte and names only its size, to keep the receipt small. */
function withoutLargeImageBytes(prompt: unknown): unknown {
  if (!Array.isArray(prompt)) return prompt;
  const image = field(prompt[1], "data");
  if (typeof image !== "string" || image.length <= 1024) return prompt;
  const bytes = Buffer.from(image, "base64");
  const expected = Buffer.alloc(10 * 1024 * 1024);
  expected.set([137, 80, 78, 71, 13, 10, 26, 10]);
  if (!bytes.equals(expected)) throw new Error("unexpected attachment bytes");
  return [
    prompt[0],
    { type: field(prompt[1], "type"), verifiedBytes: bytes.length },
    ...prompt.slice(2),
  ];
}

function recordReleaseDiagnostic(
  event: string,
  details: Readonly<Record<string, unknown>> = {},
): void {
  if (process.env.BEHAVIOR_PEER_RELEASE_DIAGNOSTICS === "1")
    appendFileSync(
      `${receipt}.release-diagnostics.jsonl`,
      `${JSON.stringify({ event, atMs: Date.now(), ...details })}\n`,
    );
}
interface RecordedMessage {
  readonly sessionUpdate: "user_message_chunk" | "agent_message_chunk";
  readonly content: unknown;
}
interface KnownFixtureSession {
  readonly cwd: string;
  phase: "open" | "closed";
  readonly history: RecordedMessage[];
}
const persistSessions = process.env.BEHAVIOR_PERSIST_SESSIONS === "1";
const persistedSessionsPath = `${receipt}.sessions.json`;
const knownSessions = new Map<string, KnownFixtureSession>();
if (persistSessions && existsSync(persistedSessionsPath)) {
  const saved = JSON.parse(readFileSync(persistedSessionsPath, "utf8")) as {
    sequence: number;
    sessions: Record<string, KnownFixtureSession>;
  };
  sequence = saved.sequence;
  for (const [id, entry] of Object.entries(saved.sessions)) knownSessions.set(id, entry);
}
function saveKnownSessions(): void {
  if (!persistSessions) return;
  writeFileSync(
    persistedSessionsPath,
    JSON.stringify({ sequence, sessions: Object.fromEntries(knownSessions) }),
  );
}
function publishOffers(sessionId: string): void {
  publishUpdate(
    {
      sessionUpdate: "available_commands_update",
      availableCommands: [
        { name: "review", description: "Review (skill)" },
        ...(clientOffers ? [{ name: "run", description: "Run (project)" }] : []),
      ],
    },
    sessionId,
  );
}
function readSessionText(params: unknown, name: string): string | undefined {
  try {
    const value = textField(params, name);
    return value.length > 0 ? value : undefined;
  } catch {
    return undefined;
  }
}
function refuseSessionRequest(request: Readonly<Record<string, unknown>>): void {
  if (request.id !== undefined)
    agent.send({
      jsonrpc: "2.0",
      id: request.id,
      error: { code: -32602, message: "invalid fixture Session input" },
    });
}
function publishUpdate(update: Readonly<Record<string, unknown>>, sessionId: string): void {
  const sessionUpdate = update.sessionUpdate;
  if (
    lifecycleProfile &&
    (sessionUpdate === "user_message_chunk" || sessionUpdate === "agent_message_chunk")
  ) {
    const session = knownSessions.get(sessionId);
    if (session === undefined) throw new Error("observed message has no known Session");
    session.history.push({ sessionUpdate, content: update.content });
    saveKnownSessions();
  }
  agent.update(update, sessionId);
}
function replayRecordedMessages(session: KnownFixtureSession, sessionId: string): void {
  for (const message of session.history) agent.update(message, sessionId);
}
function finishHeld(stopReason: "end_turn" | "cancelled"): void {
  const request = held;
  if (request === undefined) return;
  // Claim the request before emitting anything: release/cancel/close can settle it only once.
  held = undefined;
  recordReleaseDiagnostic("held-settled", { stopReason });
  if (stopReason === "end_turn") {
    const sessionId = field(request.params, "sessionId");
    if (typeof sessionId !== "string") throw new Error("held sessionId required");
    appendFileSync(receipt, `${JSON.stringify({ kind: "release", sessionId })}\n`);
    publishUpdate(
      { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "after" } },
      sessionId,
    );
  }
  agent.endTurn(request, stopReason);
  recordReleaseDiagnostic("terminal-sent", { stopReason });
}
let currentModel = "old";
let currentEffort = primaryEnter ? "high" : "low";
const savedEfforts = new Map([
  ["old", "high"],
  ["new", "low"],
]);
function restoreSavedModelEffort(modelId: string): void {
  if (!primaryEnter) return;
  const saved = savedEfforts.get(modelId);
  if (saved === undefined) throw new Error("saved model effort missing");
  currentEffort = saved;
}
function savePrimaryEnterState(): void {
  if (primaryEnter)
    writeFileSync(
      `${receipt}.state.json`,
      JSON.stringify({
        model: currentModel,
        effort: currentEffort,
        savedEfforts: Object.fromEntries(savedEfforts),
      }),
    );
}
let updatedCatalogue = false;
let clientMode = autoFallback ?? "agent";
const offeredModes = autoFallback ? ["auto", "plan", autoFallback] : ["agent", "ask", "plan"];
function settingsOptions(): unknown[] {
  return [
    {
      id: "model",
      name: "Model",
      category: "model",
      type: "select",
      currentValue: currentModel,
      options: (clientOffers && updatedCatalogue
        ? ["old", "new", "redirect"]
        : compactCase === "model-catalog"
          ? ["old", "new", "rejected"]
          : ["old", "new"]
      ).map((value) => ({ value, name: value })),
    },
    {
      id: "effort",
      name: "Effort",
      category: "thought_level",
      type: "select",
      currentValue: currentEffort,
      options: (compactCase === "primary-enter-select" && currentModel === "new"
        ? ["low"]
        : clientOffers && currentModel === "new"
          ? ["low", "medium", "high"]
          : primaryEnter || currentModel === "new" || (clientOffers && currentEffort === "high")
            ? ["low", "high"]
            : ["low"]
      ).map((value) => ({
        value,
        name: value,
      })),
    },
    ...(clientOffers
      ? [
          {
            id: "mode",
            name: "Mode",
            category: "mode",
            type: "select",
            currentValue: clientMode,
            options: offeredModes.map((value) => ({ value, name: value })),
          },
        ]
      : []),
  ];
}
function queueReleasePoolContention(): void {
  if (process.env.BEHAVIOR_PEER_RELEASE_POOL_CONTENTION !== "1") return;
  recordReleaseDiagnostic("release-pool-contention-start");
  pbkdf2("fixture", "fixture", 1_000, 32, "sha256", () => {
    recordReleaseDiagnostic("release-pool-contention-finished");
  });
}
if (releaseSocket !== undefined && existsSync(releaseSocket))
  throw new Error("release socket already exists before fixture startup");
const releaseControl =
  releaseSocket === undefined
    ? undefined
    : await listenForHeldRelease({
        socketPath: releaseSocket,
        releaseOwner(ownerId): boolean {
          const request = held;
          if (request === undefined || field(request.params, "sessionId") !== ownerId) return false;
          finishHeld("end_turn");
          return true;
        },
        recordReply(reply): void {
          appendFileSync(
            receipt,
            JSON.stringify({
              kind: "release-control",
              outcome: reply.kind,
              ownerId: reply.ownerId,
            }) + "\n",
          );
          recordReleaseDiagnostic("release-control-reply", reply);
        },
      });
recordReleaseDiagnostic("release-control-ready");
for (;;) {
  const request = await agent.readRequest();
  if (!request) break;
  const params = request.params;
  if (dailyCommands && String(request.method).startsWith("session/"))
    appendFileSync(
      receipt,
      `${JSON.stringify({ method: request.method, sessionId: field(params, "sessionId") })}\n`,
    );
  if (dailyCommands && request.method === "session/fork") {
    const parent = knownSessions.get(readSessionText(params, "sessionId") ?? "");
    if (!parent || parent.cwd !== readSessionText(params, "cwd")) {
      refuseSessionRequest(request);
      continue;
    }
    sequence += 1;
    const sessionId = `session-${sequence}`;
    knownSessions.set(sessionId, { ...parent, phase: "closed", history: [...parent.history] });
    agent.respond(request, { sessionId });
    continue;
  }
  if (lifecycleProfile && !dailyCommands && String(request.method).startsWith("session/"))
    appendFileSync(receipt, `${JSON.stringify(request)}\n`);
  if (
    lifecycleProfile &&
    [
      "session/prompt",
      "session/cancel",
      "session/close",
      "session/resume",
      "session/load",
    ].includes(String(request.method))
  ) {
    const sessionId = readSessionText(params, "sessionId");
    if (
      clientOffers &&
      sessionId === "session-1" &&
      !knownSessions.has(sessionId) &&
      (request.method === "session/load" || request.method === "session/resume")
    ) {
      knownSessions.set(sessionId, { cwd: textField(params, "cwd"), phase: "closed", history: [] });
    }
    const session = sessionId === undefined ? undefined : knownSessions.get(sessionId);
    if (sessionId === undefined || session === undefined) {
      refuseSessionRequest(request);
      continue;
    }
    if (request.method === "session/cancel" || request.method === "session/close") {
      if (held !== undefined && field(held.params, "sessionId") === sessionId)
        finishHeld("cancelled");
      if (dailyCommands && request.method === "session/close" && session.phase === "closed") {
        agent.send({
          jsonrpc: "2.0",
          id: request.id,
          error: { code: -32602, message: "Session not found" },
        });
        continue;
      }
      if (request.method === "session/close") {
        session.phase = "closed";
        saveKnownSessions();
        agent.respond(request, {});
      }
      continue;
    }
    if (request.method === "session/resume" || request.method === "session/load") {
      const cwd = readSessionText(params, "cwd");
      if (
        cwd === undefined ||
        !isAbsolute(cwd) ||
        cwd !== session.cwd ||
        (held !== undefined && field(held.params, "sessionId") === sessionId)
      ) {
        refuseSessionRequest(request);
        continue;
      }
      session.phase = "open";
      saveKnownSessions();
      // Replay only this Session's actual messages; replay itself is not new history.
      if (request.method === "session/load") replayRecordedMessages(session, sessionId);
      if (clientOffers) publishOffers(sessionId);
      agent.respond(request, clientOffers ? { configOptions: settingsOptions() } : {});
      continue;
    }
    if (
      session.phase === "closed" ||
      (held !== undefined && field(held.params, "sessionId") === sessionId)
    ) {
      refuseSessionRequest(request);
      continue;
    }
  }
  if (request.method === "cursor/list_available_models") {
    if (compactCase === "settings") {
      agent.respond(request, {
        models: ["old", "new"].map((value) => ({
          value,
          name: value,
          configOptions: [
            {
              id: "effort",
              name: "Effort",
              category: "thought_level",
              type: "select",
              currentValue: "low",
              options: (value === "old" ? ["low"] : ["low", "high"]).map((level) => ({
                value: level,
                name: level,
              })),
            },
          ],
        })),
      });
      continue;
    }
    if (primaryEnter) {
      agent.respond(request, {
        models: ["old", "new"].map((value) => ({
          value,
          name: value,
          configOptions:
            compactCase === "primary-enter"
              ? []
              : [
                  {
                    id: "effort",
                    name: "Effort",
                    category: "thought_level",
                    type: "select",
                    currentValue: value === "old" ? "high" : "low",
                    options: (value === "new" && compactCase === "primary-enter-select"
                      ? ["low"]
                      : ["low", "high"]
                    ).map((effort) => ({ value: effort, name: effort })),
                  },
                ],
        })),
      });
      continue;
    }
    if (compactCase === "held-model-catalog") {
      appendFileSync(receipt, `${JSON.stringify(request)}\n`);
      // Leave only this optional request unanswered; keep serving the same wire.
      continue;
    }
    if (compactCase === "model-catalog") {
      appendFileSync(receipt, `${JSON.stringify(request)}\n`);
      agent.respond(request, {
        models: [
          { value: "old", name: "Old", configOptions: [] },
          {
            value: "new",
            name: "New",
            configOptions: [
              {
                id: "effort",
                name: "Effort",
                category: "thought_level",
                type: "select",
                currentValue: "high",
                options: [
                  { value: "low", name: "Low" },
                  { value: "high", name: "High" },
                ],
              },
            ],
          },
          { value: "foreign", name: "Foreign", configOptions: [] },
        ],
      });
    } else agent.respond(request, {});
  } else if (request.method === "session/new") {
    const cwd = lifecycleProfile ? readSessionText(params, "cwd") : undefined;
    if (lifecycleProfile && (cwd === undefined || !isAbsolute(cwd))) {
      refuseSessionRequest(request);
      continue;
    }
    sequence += 1;
    const sessionId = `session-${sequence}`;
    if (cwd !== undefined) {
      knownSessions.set(sessionId, { cwd, phase: "open", history: [] });
      saveKnownSessions();
    }
    savePrimaryEnterState();
    agent.respond(request, {
      sessionId,
      ...(dailyCommands && autoFallback === undefined
        ? {
            modes: {
              currentModeId: "plan",
              availableModes: [
                { id: "plan", name: "Plan" },
                { id: "acceptEdits", name: "Accept edits" },
              ],
            },
          }
        : {}),
      ...(clientOffers ||
      ["settings", "model-catalog", "held-model-catalog"].includes(compactCase) ||
      primaryEnter
        ? { configOptions: settingsOptions() }
        : {}),
    });
    publishOffers(sessionId);
  } else if (
    request.method === "session/set_config_option" &&
    (clientOffers ||
      ["settings", "model-catalog", "held-model-catalog"].includes(compactCase) ||
      primaryEnter)
  ) {
    if (!lifecycleProfile) appendFileSync(receipt, `${JSON.stringify(request)}\n`);
    const configId = field(params, "configId");
    const value = field(params, "value");
    if (compactCase === "model-catalog" && configId === "model" && value === "rejected") {
      agent.send({
        jsonrpc: "2.0",
        id: request.id,
        error: { code: -32602, message: "scripted model rejection" },
      });
      continue;
    }
    if (clientOffers && configId === "mode" && typeof value === "string") {
      if (autoFallback !== undefined) clientMode = value === "auto" ? autoFallback : value;
      else clientMode = value === "plan" ? "ask" : value;
    } else if (clientOffers && configId === "model" && value === "redirect") {
      currentModel = "new";
      currentEffort = "medium";
    } else if (clientOffers && configId === "effort" && value === "high") {
      currentEffort = "low";
    } else if (configId === "model" && (value === "old" || value === "new")) {
      currentModel = value;
      restoreSavedModelEffort(value);
    } else if (
      configId === "effort" &&
      (value === "low" ||
        (value === "high" && currentModel === "new" && compactCase !== "primary-enter-select"))
    ) {
      currentEffort = value;
      if (primaryEnter) savedEfforts.set(currentModel, value);
    } else throw new Error("unexpected or stale setting write");
    savePrimaryEnterState();
    agent.respond(request, { configOptions: settingsOptions() });
  } else if (request.method === "session/prompt") {
    savePrimaryEnterState();
    if (!lifecycleProfile) appendFileSync(receipt, `${JSON.stringify(request)}\n`);
    const sessionId = field(params, "sessionId");
    if (typeof sessionId !== "string") throw new Error("sessionId required");
    const prompt = field(params, "prompt");
    const first: unknown = Array.isArray(prompt) ? prompt[0] : undefined;
    const text = field(first, "text");
    if (clientOffers && text === "refresh client catalogue") {
      updatedCatalogue = true;
      publishUpdate(
        { sessionUpdate: "config_option_update", configOptions: settingsOptions() },
        sessionId,
      );
    }
    if (clientOffers && text === "agent changes all three settings") {
      currentModel = "old";
      currentEffort = "high";
      clientMode = "agent";
      publishUpdate(
        { sessionUpdate: "config_option_update", configOptions: settingsOptions() },
        sessionId,
      );
    }
    if (dailyCommands && text === "verify the attached pair") {
      const observed = withoutLargeImageBytes(prompt);
      appendFileSync(
        receipt,
        JSON.stringify({ method: "fixture/file-prompt", prompt: observed }) + "\n",
      );
    }
    if (lifecycleProfile) {
      if (text === "hold" && held !== undefined) {
        refuseSessionRequest(request);
        continue;
      }
      const session = knownSessions.get(sessionId);
      if (session === undefined || !Array.isArray(prompt))
        throw new Error("admitted fixture Session prompt missing");
      for (const content of prompt)
        session.history.push({ sessionUpdate: "user_message_chunk", content });
    }
    if (text === "hold") {
      held = request;
      queueReleasePoolContention();
      publishUpdate(
        { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "HOLDING" } },
        sessionId,
      );
      continue;
    }
    publishUpdate(
      { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "before" } },
      sessionId,
    );
    if (text === "semantic-error") {
      publishUpdate(
        {
          sessionUpdate: "tool_call",
          toolCallId: "semantic-tool",
          title: "Compact",
          kind: "think",
          status: "completed",
          _meta: { hint: "malformed" },
        },
        sessionId,
      );
    }
    if (text === "remove-skill")
      publishUpdate(
        { sessionUpdate: "available_commands_update", availableCommands: [] },
        sessionId,
      );
    if (text === "/compact" && compactCase !== "none") {
      const hint =
        compactCase === "auto" ? "automatic" : compactCase === "malformed" ? "malformed" : "manual";
      if (compactCase !== "terminal")
        publishUpdate(
          {
            sessionUpdate: "tool_call",
            toolCallId: "compact-tool",
            title: "Compact",
            kind: "think",
            status: "in_progress",
            _meta: { hint },
          },
          sessionId,
        );
      publishUpdate(
        {
          sessionUpdate: compactCase === "terminal" ? "tool_call" : "tool_call_update",
          toolCallId: "compact-tool",
          title: "Compact",
          kind: "other",
          status: compactCase === "failed" ? "failed" : "completed",
          ...(compactCase === "terminal" ? { _meta: { hint } } : {}),
        },
        sessionId,
      );
    }
    publishUpdate(
      { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "after" } },
      sessionId,
    );
    agent.endTurn(
      request,
      text === "/compact" && compactCase === "cancelled" ? "cancelled" : "end_turn",
    );
    // As Claude does: the command it left running ends, and it answers by itself.
    if (text === "leave a command in the background") {
      startReleaseBarrier(receipt);
      void fileAppears(`${receipt}.command-ends`).then((): void => {
        publishUpdate(
          { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "FERTIG" } },
          sessionId,
        );
        publishUpdate(
          {
            sessionUpdate: "usage_update",
            used: 1000,
            size: 200000,
            _meta: { "_claude/origin": { kind: "task-notification" } },
          },
          sessionId,
        );
      });
    }
  } else if (request.method === "session/cancel") {
    if (releaseSocket !== undefined) appendFileSync(receipt, `${JSON.stringify(request)}\n`);
    if (held === undefined) {
      if (request.id !== undefined) agent.respond(request, {});
      continue;
    }
    if (compactCase === "remove-on-cancel") {
      const sessionId = field(held.params, "sessionId");
      if (typeof sessionId !== "string") throw new Error("held sessionId required");
      agent.update(
        { sessionUpdate: "available_commands_update", availableCommands: [] },
        sessionId,
      );
    }
    finishHeld("cancelled");
  } else if (request.method === "session/close") {
    if (
      releaseSocket !== undefined &&
      held !== undefined &&
      field(params, "sessionId") === field(held.params, "sessionId")
    )
      finishHeld("cancelled");
    agent.respond(request, {});
  } else if (request.id !== undefined) agent.respond(request, {});
}
if (releaseControl !== undefined) {
  releaseControl.close();
}
