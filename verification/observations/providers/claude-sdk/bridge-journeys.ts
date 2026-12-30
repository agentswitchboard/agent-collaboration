import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import {
  BridgeRpcError,
  ClaudeSdkBridgeClient,
  newUuidV7,
  projectLiveNotificationsToM3Items,
} from "./bridge-client.ts";
import {
  checkLiveImageAttachment,
  checkLivePdfAndTextAttachment,
  checkOmittedModeAutoAndFork,
} from "./bridge-attachments-and-mode.ts";

export interface LiveCheckRow {
  readonly id: string;
  readonly status: "passed" | "failed" | "not_run";
  readonly detail: string;
}

export interface BridgeLiveOptions {
  readonly bridgePath: string;
  readonly sdkEntryPath: string;
  readonly claudeExecutable: string;
  readonly evidenceDir: string;
  readonly exportM3Path: string | undefined;
}

function makeTempDir(prefix: string): string {
  const directory = mkdtempSync(join("/tmp", prefix));
  chmodSync(directory, 0o700);
  return directory;
}

async function checkFailClosedBypass(
  bridge: ClaudeSdkBridgeClient,
  unsafeDir: string,
): Promise<LiveCheckRow[]> {
  const rows: LiveCheckRow[] = [];
  try {
    await bridge.request("session/open", { kind: "create", cwd: unsafeDir, model: "haiku" });
    rows.push({
      id: "t0221-fail-closed-default-bypass",
      status: "failed",
      detail:
        "expected unauthorized_full_access refusal when settings default to bypassPermissions",
    });
  } catch (error) {
    const ok = error instanceof BridgeRpcError && error.code === "unauthorized_full_access";
    rows.push({
      id: "t0221-fail-closed-default-bypass",
      status: ok ? "passed" : "failed",
      detail: error instanceof Error ? error.message : String(error),
    });
  }
  const safeOpen = await bridge.request<{
    readonly sessionId: string;
    readonly permissionMode: string;
  }>("session/open", {
    kind: "create",
    cwd: unsafeDir,
    model: "haiku",
    permissionMode: "default",
  });
  rows.push({
    id: "t0221-explicit-safe-mode-override",
    status: safeOpen.permissionMode === "default" ? "passed" : "failed",
    detail: `sessionId=${safeOpen.sessionId} permissionMode=${safeOpen.permissionMode}`,
  });
  await bridge.request("session/close", { sessionId: safeOpen.sessionId });
  return rows;
}

async function checkSkillInvocation(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
  skills: readonly string[],
): Promise<LiveCheckRow> {
  const hasSkill = skills.some((name) => name.includes("verifier-ping"));
  const startIdx = bridge.notifications.length;
  await bridge.request("session/prompt", {
    sessionId,
    messageUuid: newUuidV7(),
    contentBlocks: [{ type: "text", text: "/verifier-ping" }],
  });
  const result = await bridge.waitForNotification(
    (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
    startIdx,
    60_000,
    "skill turn result",
  );
  const text = String(result.params["result"] ?? "");
  return {
    id: "v4-case6-skill-runs-cleanly",
    status: hasSkill && result.params["is_error"] !== true && text.length > 0 ? "passed" : "failed",
    detail: `hasSkill=${String(hasSkill)} isError=${String(result.params["is_error"])} result=${text.slice(0, 120)}`,
  };
}

async function checkUnsupportedEffort(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
): Promise<LiveCheckRow> {
  try {
    await bridge.request("session/set_setting", {
      sessionId,
      kind: "effort",
      value: "turbo-invalid",
    });
    return {
      id: "v4-case6-unsupported-effort-refused",
      status: "failed",
      detail: "expected invalid_frame refusal for unsupported effort value",
    };
  } catch (error) {
    const ok = error instanceof BridgeRpcError && error.code === "invalid_frame";
    return {
      id: "v4-case6-unsupported-effort-refused",
      status: ok ? "passed" : "failed",
      detail: error instanceof Error ? error.message : String(error),
    };
  }
}

async function checkApprovalsAndExportM3(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
  workDir: string,
  exportM3Path: string | undefined,
): Promise<LiveCheckRow[]> {
  const rows: LiveCheckRow[] = [];
  const denyMarker = join(workDir, "deny-marker.txt");
  const allowMarker = join(workDir, "allow-marker.txt");

  const denyStart = bridge.notifications.length;
  await bridge.request("session/prompt", {
    sessionId,
    messageUuid: newUuidV7(),
    contentBlocks: [
      {
        type: "text",
        text: `Use the Bash tool to run: touch "${denyMarker}". Call the tool immediately.`,
      },
    ],
  });
  const denyAsk = await bridge.waitForNotification(
    (note) => note.method === "session/approval_request" && note.params["sessionId"] === sessionId,
    denyStart,
    60_000,
    "deny approval_request",
  );
  await bridge.request("session/approval_response", {
    requestId: String(denyAsk.params["requestId"]),
    decision: { behavior: "deny", message: "Verifier denied this tool call." },
  });
  await bridge.waitForNotification(
    (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
    denyStart,
    60_000,
    "deny turn result",
  );
  rows.push({
    id: "canUseTool-approval-deny",
    status: !existsSync(denyMarker) ? "passed" : "failed",
    detail: `tool=${String(denyAsk.params["tool"])} markerExists=${String(existsSync(denyMarker))}`,
  });

  const allowStart = bridge.notifications.length;
  const allowPromptId = newUuidV7();
  const allowPromptText = `Use the Bash tool to run: printf 'ok-haiku' > "${allowMarker}" && cat "${allowMarker}". Reply with ONLY ok-haiku.`;
  const allowStartMs = Date.now();
  await bridge.request("session/prompt", {
    sessionId,
    messageUuid: allowPromptId,
    contentBlocks: [{ type: "text", text: allowPromptText }],
  });
  const allowAsk = await bridge.waitForNotification(
    (note) => note.method === "session/approval_request" && note.params["sessionId"] === sessionId,
    allowStart,
    60_000,
    "allow approval_request",
  );
  await bridge.request("session/approval_response", {
    requestId: String(allowAsk.params["requestId"]),
    decision: { behavior: "allow" },
  });
  const allowResult = await bridge.waitForNotification(
    (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
    allowStart,
    60_000,
    "allow turn result",
  );
  const content = existsSync(allowMarker) ? readFileSync(allowMarker, "utf8") : "";
  rows.push({
    id: "canUseTool-approval-allow",
    status: content.includes("ok-haiku") ? "passed" : "failed",
    detail: `tool=${String(allowAsk.params["tool"])} file=${JSON.stringify(content)} cost=${String(allowResult.params["total_cost_usd"])}`,
  });

  const turnNotes = bridge.notifications
    .slice(allowStart)
    .filter((note) => note.params["sessionId"] === sessionId);
  const m3Items = projectLiveNotificationsToM3Items({
    turnId: allowPromptId,
    promptText: allowPromptText,
    notifications: turnNotes,
    firstSeenAtMs: allowStartMs,
  });
  if (exportM3Path !== undefined && m3Items.length > 0) {
    mkdirSync(dirname(exportM3Path), { recursive: true });
    writeFileSync(exportM3Path, `${m3Items.map((item) => JSON.stringify(item)).join("\n")}\n`);
  }
  const hasAll =
    m3Items.some((item) => item.body.kind === "user") &&
    m3Items.some((item) => item.body.kind === "assistant" && item.body.body.kind === "toolCall") &&
    m3Items.some((item) => item.body.kind === "assistant" && item.body.body.kind === "message") &&
    m3Items.some((item) => item.body.kind === "session" && item.body.body.kind === "usage");
  rows.push({
    id: "d107-live-m3-items-exported",
    status: hasAll ? "passed" : "failed",
    detail: `items=${m3Items.length} exported=${String(exportM3Path ?? "none")}`,
  });
  return rows;
}

function turnToolCancelled(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
  fromIdx: number,
): boolean {
  return bridge.notifications.slice(fromIdx).some((note) => {
    if (note.method !== "session/user" || note.params["sessionId"] !== sessionId) return false;
    const msg = note.params["message"];
    if (typeof msg !== "object" || msg === null) return false;
    const content = (msg as { readonly content?: unknown }).content;
    if (!Array.isArray(content)) return false;
    return content.some(
      (block) =>
        typeof block === "object" &&
        block !== null &&
        (block as { readonly type?: unknown }).type === "tool_result" &&
        (block as { readonly is_error?: unknown }).is_error === true,
    );
  });
}

async function drainFollowUpSteerTurn(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
  afterIdx: number,
): Promise<string> {
  try {
    const followUp = await bridge.waitForNotification(
      (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
      afterIdx,
      60_000,
      "follow-up steer result",
    );
    return String(followUp.params["result"] ?? "");
  } catch {
    return "";
  }
}

async function checkMidTurnSteer(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
  workDir: string,
): Promise<LiveCheckRow[]> {
  const rows: LiveCheckRow[] = [];
  const startIdx = bridge.notifications.length;
  const steerUuid = newUuidV7();
  const phaseFile = join(workDir, "steer-phase.txt");
  await bridge.request("session/prompt", {
    sessionId,
    messageUuid: newUuidV7(),
    contentBlocks: [
      {
        type: "text",
        text: `Use the Bash tool to run: sleep 3 && printf 'phase-one' > "${phaseFile}" && cat "${phaseFile}". After it finishes, write a one-line summary.`,
      },
    ],
  });
  const firstEvent = await bridge.waitForNotification(
    (note) =>
      (note.method === "session/approval_request" || note.method === "session/result") &&
      note.params["sessionId"] === sessionId,
    startIdx,
    60_000,
    "steer approval_request or result",
  );
  if (firstEvent.method !== "session/approval_request") {
    rows.push({
      id: "steer-while-waiting-for-answer",
      status: "failed",
      detail: "turn finished before approval_request",
    });
    return rows;
  }
  const blockedSteer = await bridge.request<{ readonly outcome: string }>("session/steer", {
    sessionId,
    messageUuid: newUuidV7(),
    contentBlocks: [{ type: "text", text: "blocked while waiting for approval" }],
    allowStartWhenIdle: false,
  });
  rows.push({
    id: "steer-while-waiting-for-answer",
    status: blockedSteer.outcome === "waitsForAnswer" ? "passed" : "failed",
    detail: JSON.stringify(blockedSteer),
  });
  await bridge.request("session/approval_response", {
    requestId: String(firstEvent.params["requestId"]),
    decision: { behavior: "allow" },
  });
  const midSteer = await bridge.request<{ readonly outcome: string }>("session/steer", {
    sessionId,
    messageUuid: steerUuid,
    contentBlocks: [
      { type: "text", text: "Also include the exact token STEER-DEL11-OK in your final line." },
    ],
    allowStartWhenIdle: false,
  });
  const firstResult = await bridge.waitForNotification(
    (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
    startIdx,
    90_000,
    "steer turn result",
  );
  const firstResultIdx = bridge.notifications.lastIndexOf(firstResult);
  const firstText = String(firstResult.params["result"] ?? "");
  const credited = Array.isArray(firstResult.params["user_message_uuids"])
    ? firstResult.params["user_message_uuids"].map(String)
    : [];
  const toolCancelled = turnToolCancelled(bridge, sessionId, startIdx);
  const phaseContent = existsSync(phaseFile) ? readFileSync(phaseFile, "utf8") : "";
  const followUpText = credited.includes(steerUuid)
    ? ""
    : await drainFollowUpSteerTurn(bridge, sessionId, firstResultIdx + 1);
  const nonInterruptingPassed =
    midSteer.outcome === "enqueued" &&
    !toolCancelled &&
    phaseContent.includes("phase-one") &&
    (firstText.includes("STEER-DEL11-OK") || credited.includes(steerUuid));
  rows.push({
    id: "mid-turn-non-interrupting-steer",
    status: nonInterruptingPassed ? "passed" : "failed",
    detail: `outcome=${midSteer.outcome} toolCancelled=${String(toolCancelled)} phaseFile=${JSON.stringify(phaseContent)} credited=${JSON.stringify(credited)} firstResult=${firstText.slice(0, 100)} followUp=${followUpText.slice(0, 100)}`,
  });
  return rows;
}

async function checkAskUserQuestion(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
): Promise<LiveCheckRow> {
  const startIdx = bridge.notifications.length;
  await bridge.request("session/prompt", {
    sessionId,
    messageUuid: newUuidV7(),
    contentBlocks: [
      {
        type: "text",
        text: 'Call the AskUserQuestion tool with one question "Pick color?" and options "Red" and "Blue". After I answer, reply with ONLY my choice.',
      },
    ],
  });
  try {
    const ask = await bridge.waitForNotification(
      (note) =>
        (note.method === "session/question_request" ||
          note.method === "session/approval_request" ||
          note.method === "session/result") &&
        note.params["sessionId"] === sessionId,
      startIdx,
      45_000,
      "AskUserQuestion request",
    );
    if (ask.method === "session/result") {
      return {
        id: "canUseTool-ask-user-question",
        status: "failed",
        detail: `model completed without calling AskUserQuestion: ${String(ask.params["result"] ?? "").slice(0, 140)}`,
      };
    }
    await bridge.request("session/approval_response", {
      requestId: String(ask.params["requestId"]),
      decision: {
        behavior: "allow",
        updatedInput: {
          ...(typeof ask.params["input"] === "object" && ask.params["input"] !== null
            ? (ask.params["input"] as Record<string, unknown>)
            : {}),
          answers: { "Pick color?": "Blue" },
        },
      },
    });
    const result = await bridge.waitForNotification(
      (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
      startIdx,
      60_000,
      "AskUserQuestion result",
    );
    return {
      id: "canUseTool-ask-user-question",
      status:
        ask.method === "session/question_request" &&
        String(result.params["result"] ?? "").includes("Blue")
          ? "passed"
          : "failed",
      detail: `method=${ask.method} result=${String(result.params["result"] ?? "").slice(0, 160)}`,
    };
  } catch (error) {
    return {
      id: "canUseTool-ask-user-question",
      status: "failed",
      detail: error instanceof Error ? error.message : String(error),
    };
  }
}

async function checkPlanModelTruthAndBtw(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
  workDir: string,
): Promise<LiveCheckRow[]> {
  const rows: LiveCheckRow[] = [];
  const planSet = await bridge.request<{ readonly applied: boolean; readonly mode?: string }>(
    "session/set_setting",
    { sessionId, kind: "mode", value: "plan", allowDangerouslySkipPermissions: false },
  );
  const planStart = bridge.notifications.length;
  await bridge.request("session/prompt", {
    sessionId,
    messageUuid: newUuidV7(),
    contentBlocks: [{ type: "text", text: "In plan mode, reply with ONLY PLAN-OK." }],
  });
  const planResult = await bridge.waitForNotification(
    (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
    planStart,
    60_000,
    "plan result",
  );
  const assistant = bridge.notifications
    .slice(planStart)
    .find(
      (note) =>
        note.method === "session/assistant" &&
        note.params["sessionId"] === sessionId &&
        note.params["parent_tool_use_id"] == null,
    );
  const assistantModel =
    typeof assistant?.params["message"] === "object" && assistant.params["message"] !== null
      ? String((assistant.params["message"] as { readonly model?: unknown }).model ?? "")
      : "";
  const modelUsageKeys =
    typeof planResult.params["modelUsage"] === "object" && planResult.params["modelUsage"] !== null
      ? Object.keys(planResult.params["modelUsage"] as Record<string, unknown>)
      : [];
  rows.push({
    id: "t0092-plan-mode-model-truth",
    status:
      planSet.applied && planSet.mode === "plan" && assistantModel.length > 0 ? "passed" : "failed",
    detail: `mode=${String(planSet.mode)} assistantModel=${assistantModel} modelUsage=${JSON.stringify(modelUsageKeys)}`,
  });

  const btwStart = bridge.notifications.length;
  const btw = await bridge.request<{ readonly answer: string; readonly isError: boolean }>(
    "session/side_question",
    {
      parentSessionId: sessionId,
      cwd: workDir,
      question: "What word did I ask you to reply with in plan mode? Reply in one word.",
      timeoutMs: 60_000,
    },
  );
  const btwNotes = bridge.notifications.slice(btwStart);
  const forkCreated = btwNotes.some((n) => n.method === "session/ephemeral_fork_created");
  const forkDeleted = btwNotes.some((n) => n.method === "session/ephemeral_fork_deleted");
  const askedApproval = btwNotes.some((n) => n.method === "session/approval_request");
  rows.push({
    id: "btw-ephemeral-side-question",
    status:
      !btw.isError && btw.answer.length > 0 && forkCreated && forkDeleted && !askedApproval
        ? "passed"
        : "failed",
    detail: `answer=${btw.answer.slice(0, 120)} forkCreated=${String(forkCreated)} forkDeleted=${String(forkDeleted)} approval=${String(askedApproval)}`,
  });
  return rows;
}

async function checkInterrupt(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
): Promise<LiveCheckRow> {
  const intStart = bridge.notifications.length;
  await bridge.request("session/prompt", {
    sessionId,
    messageUuid: newUuidV7(),
    contentBlocks: [
      {
        type: "text",
        text: "Write a 200-word story about a lighthouse keeper counting waves one by one.",
      },
    ],
  });
  await bridge.waitForNotification(
    (note) =>
      (note.method === "session/partial" || note.method === "session/assistant") &&
      note.params["sessionId"] === sessionId,
    intStart,
    45_000,
    "interruptible turn start",
  );
  try {
    const res = await bridge.request<{ readonly stillQueued: readonly string[] }>(
      "session/interrupt",
      { sessionId, cancelQueued: true },
    );
    await bridge.waitForNotification(
      (note) =>
        (note.method === "session/result" ||
          (note.method === "session/state_changed" && note.params["state"] === "idle")) &&
        note.params["sessionId"] === sessionId,
      intStart,
      30_000,
      "post-interrupt settle",
    );
    const recoverStart = bridge.notifications.length;
    await bridge.request("session/prompt", {
      sessionId,
      messageUuid: newUuidV7(),
      contentBlocks: [{ type: "text", text: "Reply with ONLY AFTER-INTERRUPT-OK." }],
    });
    const recoverResult = await bridge.waitForNotification(
      (note) => note.method === "session/result" && note.params["sessionId"] === sessionId,
      recoverStart,
      60_000,
      "post-interrupt recovery result",
    );
    const recoverText = String(recoverResult.params["result"] ?? "");
    return {
      id: "turn-interrupt-and-recover",
      status: recoverText.includes("AFTER-INTERRUPT-OK") ? "passed" : "failed",
      detail: `interrupt=${JSON.stringify(res)} recovery=${recoverText.slice(0, 100)}`,
    };
  } catch (error) {
    return {
      id: "turn-interrupt-and-recover",
      status: "failed",
      detail: error instanceof Error ? error.message : String(error),
    };
  }
}

async function runSingleReload(
  options: BridgeLiveOptions,
  sessionId: string,
  workDir: string,
  permissionMode: "default" | "plan",
  wireLog: unknown[],
): Promise<LiveCheckRow> {
  const fresh = ClaudeSdkBridgeClient.start({
    bridgePath: options.bridgePath,
    sdkEntryPath: options.sdkEntryPath,
    claudeExecutable: options.claudeExecutable,
  });
  const rowId =
    permissionMode === "default"
      ? "t0067-reload-default-mode-restores-model-effort"
      : "t0067-t0092-reload-plan-mode-haiku";
  try {
    await fresh.request("initialize", {});
    const reloaded = await fresh.request<{
      readonly sessionId: string;
      readonly model: string;
      readonly permissionMode: string;
      readonly effort?: string | null;
    }>("session/open", {
      kind: "load",
      sessionId,
      cwd: workDir,
      permissionMode,
      model: "haiku",
      effort: "low",
    });
    const replays = fresh.notifications.filter(
      (note) => note.method === "session/replay" && note.params["sessionId"] === sessionId,
    );
    const btwLeaked = replays.some((note) =>
      JSON.stringify(note.params).includes("What word did I ask you to reply with in plan mode?"),
    );
    await fresh.request("session/close", { sessionId });
    const modelOk =
      permissionMode === "default"
        ? reloaded.model.toLowerCase().includes("haiku")
        : reloaded.model.length > 0;
    return {
      id: rowId,
      status:
        reloaded.sessionId === sessionId &&
        reloaded.permissionMode === permissionMode &&
        modelOk &&
        reloaded.effort === "low" &&
        replays.length > 0 &&
        !btwLeaked
          ? "passed"
          : "failed",
      detail: `mode=${reloaded.permissionMode} model=${reloaded.model} effort=${String(reloaded.effort)} replayed=${replays.length} btwLeaked=${String(btwLeaked)}`,
    };
  } catch (error) {
    return {
      id: rowId,
      status: "failed",
      detail: error instanceof Error ? error.message : String(error),
    };
  } finally {
    wireLog.push(...fresh.notifications);
    await fresh.stop();
  }
}

async function checkReloadAcrossBridgeRestart(
  bridge: ClaudeSdkBridgeClient,
  sessionId: string,
  workDir: string,
  options: BridgeLiveOptions,
  wireLog: unknown[],
): Promise<LiveCheckRow[]> {
  wireLog.push(...bridge.notifications);
  await bridge.request("session/close", { sessionId });
  await bridge.stop();
  const defaultRow = await runSingleReload(options, sessionId, workDir, "default", wireLog);
  const planRow = await runSingleReload(options, sessionId, workDir, "plan", wireLog);
  const autoRows = await checkOmittedModeAutoAndFork(options, sessionId, workDir, wireLog);
  return [defaultRow, planRow, ...autoRows];
}

export async function runBridgeLiveChecks(options: BridgeLiveOptions): Promise<LiveCheckRow[]> {
  const rows: LiveCheckRow[] = [];
  const workDir = makeTempDir("sb-sdk-live-");
  mkdirSync(join(workDir, ".claude", "skills", "verifier-ping"), { recursive: true, mode: 0o700 });
  writeFileSync(
    join(workDir, ".claude", "skills", "verifier-ping", "SKILL.md"),
    "---\nname: verifier-ping\ndescription: Reply with VERIFIER-SKILL-OK\n---\nReply with ONLY VERIFIER-SKILL-OK.\n",
    { mode: 0o600 },
  );
  const unsafeDir = makeTempDir("sb-sdk-unsafe-");
  mkdirSync(join(unsafeDir, ".claude"), { recursive: true, mode: 0o700 });
  writeFileSync(
    join(unsafeDir, ".claude", "settings.local.json"),
    JSON.stringify({ permissions: { defaultMode: "bypassPermissions" } }),
    { mode: 0o600 },
  );

  const wireLog: unknown[] = [];
  const bridge = ClaudeSdkBridgeClient.start({
    bridgePath: options.bridgePath,
    sdkEntryPath: options.sdkEntryPath,
    claudeExecutable: options.claudeExecutable,
  });

  try {
    const init = await bridge.request<{ readonly sdkVersion: string }>("initialize", {});
    rows.push({
      id: "bridge-initialize",
      status: init.sdkVersion === "0.3.341" ? "passed" : "failed",
      detail: JSON.stringify(init),
    });
    rows.push(...(await checkFailClosedBypass(bridge, unsafeDir)));

    const opened = await bridge.request<{
      readonly sessionId: string;
      readonly model: string;
      readonly commands: ReadonlyArray<{ readonly name: string }>;
      readonly skills: readonly string[];
    }>("session/open", {
      kind: "create",
      cwd: workDir,
      model: "haiku",
      permissionMode: "default",
    });
    const sessionId = opened.sessionId;
    rows.push({
      id: "v4-case6-commands-skills-listed",
      status:
        Array.isArray(opened.commands) &&
        Array.isArray(opened.skills) &&
        opened.commands.length > 0 &&
        opened.skills.includes("verifier-ping")
          ? "passed"
          : "failed",
      detail: `sessionId=${sessionId} model=${opened.model} commands=${opened.commands.length} skills=${JSON.stringify(opened.skills)}`,
    });
    rows.push(await checkSkillInvocation(bridge, sessionId, opened.skills));
    rows.push(await checkUnsupportedEffort(bridge, sessionId));

    const idleSteer = await bridge.request<{ readonly outcome: string }>("session/steer", {
      sessionId,
      messageUuid: newUuidV7(),
      contentBlocks: [{ type: "text", text: "steer while idle" }],
      allowStartWhenIdle: false,
    });
    rows.push({
      id: "d83-idle-steer-refused",
      status: idleSteer.outcome === "needsPrompt" ? "passed" : "failed",
      detail: JSON.stringify(idleSteer),
    });

    rows.push(await checkLiveImageAttachment(bridge, sessionId));
    rows.push(await checkLivePdfAndTextAttachment(bridge, sessionId));
    rows.push(
      ...(await checkApprovalsAndExportM3(bridge, sessionId, workDir, options.exportM3Path)),
    );
    rows.push(...(await checkMidTurnSteer(bridge, sessionId, workDir)));
    rows.push(await checkAskUserQuestion(bridge, sessionId));
    rows.push(...(await checkPlanModelTruthAndBtw(bridge, sessionId, workDir)));
    rows.push(await checkInterrupt(bridge, sessionId));
    rows.push(
      ...(await checkReloadAcrossBridgeRestart(bridge, sessionId, workDir, options, wireLog)),
    );
  } finally {
    if (wireLog.length === 0) wireLog.push(...bridge.notifications);
    await bridge.stop();
    mkdirSync(options.evidenceDir, { recursive: true, mode: 0o700 });
    writeFileSync(
      join(options.evidenceDir, "bridge-live-notifications.jsonl"),
      `${wireLog.map((entry) => JSON.stringify(entry)).join("\n")}\n`,
      { mode: 0o600 },
    );
    rmSync(workDir, { recursive: true, force: true });
    rmSync(unsafeDir, { recursive: true, force: true });
  }
  return rows;
}
