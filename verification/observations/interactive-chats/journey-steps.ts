import { newOperationId } from "../mcp-control/transport/journey-requests.ts";
import type { ClientSession } from "./client-runners.ts";
import type { DebugHostProcess } from "./host-driver.ts";
import {
  MATRIX_TOOLS,
  extractIdWithProseFallback,
  findDelegateTarget,
  harnessEndpointId,
  initCells,
  instructionFor,
  nextFiveMinuteUtcIso,
  recordCell,
  tellsHowToJoin,
} from "./journey-cells.ts";
import type { ServedToolCatalog } from "./schema-validator.ts";
import type {
  AdmitResult,
  CellVerdict,
  ClientJourneyReport,
  HostPublication,
  TurnObservation,
} from "./types.ts";

export { MATRIX_TOOLS, harnessEndpointId, tellsHowToJoin };

async function ensureSessionId(session: ClientSession, turns: TurnObservation[]): Promise<string> {
  const existing = session.sessionId();
  if (existing !== undefined && existing !== "") return existing;
  const probe = await session.sendTurn(
    "discover_session_id",
    "Reply with READY only. Do not call any tools.",
  );
  turns.push(probe);
  const learned = probe.sessionId ?? session.sessionId();
  if (learned === undefined || learned === "") {
    throw new Error(`could not determine session ID from ${session.client} stream output`);
  }
  return learned;
}

export async function runOldCodeProbe(
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
  session: ClientSession,
): Promise<ClientJourneyReport> {
  const turns: TurnObservation[] = [];
  const cells = initCells();
  const chatId = await ensureSessionId(session, turns);
  const admitResult = await host.admitChat(`old-${session.client}`, {
    harness: session.client,
    sessionId: chatId,
  });
  const turn = await session.sendTurn(
    "old_code_message_address",
    instructionFor(session.client, catalog, "message_address", { callerSessionId: chatId }),
  );
  turns.push(turn);
  recordCell(cells, "message_address", turn, "message_address", session.client, catalog);
  return {
    client: session.client,
    oneProcessAllTurns: session.oneProcessAllTurns,
    sessionId: chatId,
    admitResult,
    turns,
    postRestartTurns: [],
    cells,
  };
}

async function runBoardSteps(
  session: ClientSession,
  catalog: ServedToolCatalog,
  pub: HostPublication,
  chatId: string,
  turns: TurnObservation[],
  cells: Record<string, CellVerdict>,
): Promise<void> {
  const areaTurn = await session.sendTurn(
    "area_create",
    instructionFor(session.client, catalog, "area_create", {
      callerSessionId: chatId,
      workspaceId: pub.workspaceId,
      name: `verify-${session.client}`,
      description: `Verification area for ${session.client}`,
      requestId: newOperationId(),
    }),
  );
  turns.push(areaTurn);
  const areaCall = recordCell(
    cells,
    "area_create",
    areaTurn,
    "area_create",
    session.client,
    catalog,
  );
  const areaId = extractIdWithProseFallback(
    areaCall,
    ["areaId", "id"],
    /Created:\s*area\s+([0-9a-f-]{36})/iu,
  );
  if (areaId === undefined) return;

  const threadTurn = await session.sendTurn(
    "thread_create",
    instructionFor(session.client, catalog, "thread_create", {
      callerSessionId: chatId,
      workspaceId: pub.workspaceId,
      areaId,
      title: `verify-thread-${session.client}`,
      body: "Opening verification post",
      requestId: newOperationId(),
    }),
  );
  turns.push(threadTurn);
  const threadCall = recordCell(
    cells,
    "thread_create",
    threadTurn,
    "thread_create",
    session.client,
    catalog,
  );
  const threadId = extractIdWithProseFallback(
    threadCall,
    ["threadId", "id"],
    /Created:\s*thread\s+([0-9a-f-]{36})/iu,
  );
  if (threadId === undefined) return;

  const postTurn = await session.sendTurn(
    "thread_post",
    instructionFor(session.client, catalog, "thread_post", {
      callerSessionId: chatId,
      workspaceId: pub.workspaceId,
      threadId,
      body: "Follow-up verification reply",
      requestId: newOperationId(),
    }),
  );
  turns.push(postTurn);
  recordCell(cells, "thread_post", postTurn, "thread_post", session.client, catalog);
}

async function runDelegateCloseAndReopen(
  session: ClientSession,
  catalog: ServedToolCatalog,
  target: { endpoint: { serviceId: string; endpointId: string }; sessionId: string },
  actor: { endpoint: { serviceId: string; endpointId: string }; sessionId: string },
  turns: TurnObservation[],
  cells: Record<string, CellVerdict>,
): Promise<void> {
  const closeOperationId = newOperationId();
  const closeTurn = await session.sendTurn(
    "conversation_close",
    instructionFor(session.client, catalog, "conversation_close", {
      operationId: closeOperationId,
      target,
      requestedBy: actor,
      approver: actor,
    }),
  );
  turns.push(closeTurn);
  const closeCall = recordCell(
    cells,
    "conversation_close",
    closeTurn,
    "conversation_close",
    session.client,
    catalog,
  );
  const waitOpId =
    extractIdWithProseFallback(
      closeCall,
      ["operationId"],
      /operation(?:Id)?\s+([0-9a-f-]{36})/iu,
    ) ?? closeOperationId;

  const closeWaitTurn = await session.sendTurn(
    "conversation_close_wait",
    instructionFor(session.client, catalog, "conversation_operation_wait", {
      operationId: waitOpId,
      timeoutSeconds: 15,
    }),
  );
  turns.push(closeWaitTurn);
  recordCell(
    cells,
    "conversation_close_wait",
    closeWaitTurn,
    "conversation_operation_wait",
    session.client,
    catalog,
  );

  const reopenTurn = await session.sendTurn(
    "conversation_reopen",
    instructionFor(session.client, catalog, "conversation_reopen", {
      operationId: newOperationId(),
      target,
      requestedBy: actor,
      approver: actor,
    }),
  );
  turns.push(reopenTurn);
  recordCell(
    cells,
    "conversation_reopen",
    reopenTurn,
    "conversation_reopen",
    session.client,
    catalog,
  );
}

async function runDelegateSteps(
  session: ClientSession,
  catalog: ServedToolCatalog,
  pub: HostPublication,
  chatId: string,
  workDir: string,
  turns: TurnObservation[],
  cells: Record<string, CellVerdict>,
): Promise<{ endpoint: { serviceId: string; endpointId: string }; sessionId: string } | undefined> {
  const actor = {
    endpoint: { serviceId: pub.serviceId, endpointId: harnessEndpointId(session.client) },
    sessionId: chatId,
  };
  const createTurn = await session.sendTurn(
    "conversation_create_and_prompt",
    instructionFor(session.client, catalog, "conversation_create_and_prompt", {
      create: {
        operationId: newOperationId(),
        endpoint: { serviceId: pub.serviceId, endpointId: "cursor-local" },
        createdBy: actor,
        approver: actor,
        workingDirectory: workDir,
        access: "write-restricted",
        mode: "plan",
      },
      promptOperationId: newOperationId(),
      message: { kind: "humanUser", text: "Hello delegate from interactive chat verification" },
      timeoutSeconds: 20,
    }),
  );
  turns.push(createTurn);
  const createCall = recordCell(
    cells,
    "conversation_create_and_prompt",
    createTurn,
    "conversation_create_and_prompt",
    session.client,
    catalog,
  );
  const target = findDelegateTarget(createCall?.structuredContent);
  if (target === undefined) return undefined;

  const promptTurn = await session.sendTurn(
    "conversation_prompt",
    instructionFor(session.client, catalog, "conversation_prompt", {
      operationId: newOperationId(),
      target,
      requestedBy: actor,
      message: { kind: "humanUser", text: "Second delegate prompt" },
      timeoutSeconds: 20,
    }),
  );
  turns.push(promptTurn);
  recordCell(
    cells,
    "conversation_prompt",
    promptTurn,
    "conversation_prompt",
    session.client,
    catalog,
  );

  const settingsTurn = await session.sendTurn(
    "conversation_settings_set",
    instructionFor(session.client, catalog, "conversation_settings_set", {
      target,
      actor,
      setting: "mode",
      value: "ask",
    }),
  );
  turns.push(settingsTurn);
  recordCell(
    cells,
    "conversation_settings_set",
    settingsTurn,
    "conversation_settings_set",
    session.client,
    catalog,
  );

  await runDelegateCloseAndReopen(session, catalog, target, actor, turns, cells);
  return target;
}

async function runWakeAndApprovalSteps(
  session: ClientSession,
  catalog: ServedToolCatalog,
  pub: HostPublication,
  chatId: string,
  turns: TurnObservation[],
  cells: Record<string, CellVerdict>,
): Promise<void> {
  const wakeTurn = await session.sendTurn(
    "wake_send",
    instructionFor(session.client, catalog, "wake_send", {
      callerSessionId: chatId,
      operationId: newOperationId(),
      target: { machineId: pub.machineId, sessionId: chatId },
      timing: { kind: "at", at: nextFiveMinuteUtcIso(15) },
      expiry: { kind: "none" },
      text: `wake check from ${session.client}`,
      deliveryMode: "auto",
      onExisting: "replace",
    }),
  );
  turns.push(wakeTurn);
  const wakeCall = recordCell(cells, "wake_send", wakeTurn, "wake_send", session.client, catalog);
  const wakeId = extractIdWithProseFallback(wakeCall, ["wakeId", "id"], /wake\s+([0-9a-f-]{36})/iu);
  if (wakeId !== undefined) {
    const cancelTurn = await session.sendTurn(
      "wake_cancel",
      instructionFor(session.client, catalog, "wake_cancel", {
        callerSessionId: chatId,
        operationId: newOperationId(),
        wakeId,
      }),
    );
    turns.push(cancelTurn);
    recordCell(cells, "wake_cancel", cancelTurn, "wake_cancel", session.client, catalog);
  }

  const approvalTurn = await session.sendTurn(
    "approval_list",
    instructionFor(session.client, catalog, "approval_list", { callerSessionId: chatId }),
  );
  turns.push(approvalTurn);
  recordCell(cells, "approval_list", approvalTurn, "approval_list", session.client, catalog);
}

export async function runClientPrimaryJourney(
  host: DebugHostProcess,
  catalog: ServedToolCatalog,
  session: ClientSession,
  workDir: string,
): Promise<{
  readonly report: ClientJourneyReport;
  readonly delegateTarget?:
    | { endpoint: { serviceId: string; endpointId: string }; sessionId: string }
    | undefined;
}> {
  const pub = host.publication;
  const turns: TurnObservation[] = [];
  const cells = initCells();
  const chatId = await ensureSessionId(session, turns);

  const preAddrTurn = await session.sendTurn(
    "pre_admission_message_address",
    instructionFor(session.client, catalog, "message_address", { callerSessionId: chatId }),
  );
  turns.push(preAddrTurn);
  recordCell(
    cells,
    "pre_admission_message_address",
    preAddrTurn,
    "message_address",
    session.client,
    catalog,
  );

  const preWakeTurn = await session.sendTurn(
    "pre_admission_wake_list",
    instructionFor(session.client, catalog, "wake_list", { callerSessionId: chatId }),
  );
  turns.push(preWakeTurn);
  recordCell(cells, "pre_admission_wake_list", preWakeTurn, "wake_list", session.client, catalog);

  const admitResult: AdmitResult = await host.admitChat(`admit-${session.client}`, {
    harness: session.client,
    sessionId: chatId,
  });

  const wakeListTurn = await session.sendTurn(
    "wake_list",
    instructionFor(session.client, catalog, "wake_list", { callerSessionId: chatId }),
  );
  turns.push(wakeListTurn);
  recordCell(cells, "wake_list", wakeListTurn, "wake_list", session.client, catalog);

  const addrTurn = await session.sendTurn(
    "message_address",
    instructionFor(session.client, catalog, "message_address", { callerSessionId: chatId }),
  );
  turns.push(addrTurn);
  recordCell(cells, "message_address", addrTurn, "message_address", session.client, catalog);

  const sendTurn = await session.sendTurn(
    "message_send",
    instructionFor(session.client, catalog, "message_send", {
      callerSessionId: chatId,
      to: { machineId: pub.machineId, sessionId: chatId },
      body: `self-ping from ${session.client}`,
      requestId: newOperationId(),
    }),
  );
  turns.push(sendTurn);
  recordCell(cells, "message_send", sendTurn, "message_send", session.client, catalog);

  const inboxTurn = await session.sendTurn(
    "message_inbox",
    instructionFor(session.client, catalog, "message_inbox", { callerSessionId: chatId, limit: 5 }),
  );
  turns.push(inboxTurn);
  recordCell(cells, "message_inbox", inboxTurn, "message_inbox", session.client, catalog);

  await runBoardSteps(session, catalog, pub, chatId, turns, cells);
  await runWakeAndApprovalSteps(session, catalog, pub, chatId, turns, cells);

  const delegateTarget = await runDelegateSteps(
    session,
    catalog,
    pub,
    chatId,
    workDir,
    turns,
    cells,
  );

  return {
    report: {
      client: session.client,
      oneProcessAllTurns: session.oneProcessAllTurns,
      sessionId: chatId,
      admitResult,
      turns,
      postRestartTurns: [],
      cells,
    },
    delegateTarget,
  };
}

export async function runClientPostRestartChecks(
  pub: HostPublication,
  catalog: ServedToolCatalog,
  session: ClientSession,
  chatId: string,
  workDir: string,
  existingCells: Record<string, CellVerdict>,
): Promise<readonly TurnObservation[]> {
  const turns: TurnObservation[] = [];
  const coordTurn = await session.sendTurn(
    "post_restart_coordination",
    instructionFor(session.client, catalog, "wake_list", { callerSessionId: chatId }),
  );
  turns.push(coordTurn);
  recordCell(
    existingCells,
    "post_restart_coordination",
    coordTurn,
    "wake_list",
    session.client,
    catalog,
  );

  const workspaceTurn = await session.sendTurn(
    "post_restart_workspace",
    instructionFor(session.client, catalog, "workspace_list", {
      callerSessionId: chatId,
      cursor: { order: "newestFirst", position: null },
      limit: 20,
    }),
  );
  turns.push(workspaceTurn);
  recordCell(
    existingCells,
    "post_restart_workspace",
    workspaceTurn,
    "workspace_list",
    session.client,
    catalog,
  );

  const actor = {
    endpoint: { serviceId: pub.serviceId, endpointId: harnessEndpointId(session.client) },
    sessionId: chatId,
  };
  const sessionTurn = await session.sendTurn(
    "post_restart_session",
    instructionFor(session.client, catalog, "conversation_create", {
      operationId: newOperationId(),
      endpoint: { serviceId: pub.serviceId, endpointId: "cursor-local" },
      createdBy: actor,
      approver: actor,
      workingDirectory: workDir,
      access: "write-restricted",
      mode: "plan",
      timeoutSeconds: 20,
    }),
  );
  turns.push(sessionTurn);
  recordCell(
    existingCells,
    "post_restart_session",
    sessionTurn,
    "conversation_create",
    session.client,
    catalog,
  );
  return turns;
}
