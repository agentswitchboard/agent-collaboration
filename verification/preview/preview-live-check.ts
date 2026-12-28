import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { z } from "zod";
import { requestIdentity } from "../clients/request-identity.ts";
import { findString } from "../observations/features/board.ts";
import { lastJsonLine, refusalFrom, RouterRefusal } from "../observations/features/router-cli.ts";
import { findSession, type SessionRef } from "../observations/features/session-work.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { macEnvironment } from "./preview-accounts.ts";
import { requireSigned } from "./preview-build.ts";
import { CentralLink, PreviewOwner } from "./preview-central-signin.ts";
import { connectionsTo, descendantsOf, livingRecords } from "./preview-down.ts";
import type { PreviewRow, ReadyState } from "./preview-schemas.ts";
import { requireConnected } from "./preview-stack.ts";

type Ask = (args: string[]) => unknown;

function caller(state: ReadyState, index: 0 | 1): Ask {
  const { macs, callerSessionId, otherCallerSessionId } = state.addresses;
  const mac = macs[index];
  const session = index === 0 ? callerSessionId : otherCallerSessionId;
  if (!session) throw new Error("missing admitted preview caller");
  return (args) => {
    const executable = requireSigned(state.binaries.agentCollaboration.path);
    const environment = { ...macEnvironment(mac), SWITCHBOARD_SESSION_ID: session };
    const command = [...args, "--service-directory", mac.serviceDirectory, "--json"];
    const result = spawnSync(executable, command, {
      cwd: mac.folder,
      env: environment,
      encoding: "utf8",
      timeout: args[0] === "conversation" ? 95_000 : 45_000,
    });
    if (result.error) throw result.error;
    if (result.status !== 0) {
      throw commandRefusal(args, result.status, result.stdout, result.stderr);
    }
    return lastJsonLine(result.stdout);
  };
}

export function commandRefusal(
  args: string[],
  status: number | null,
  stdout: string,
  stderr: string,
): RouterRefusal {
  const refusal = refusalFrom(stdout, stderr);
  const sensitive = /authorization|bearer|token|password|secret|api[_-]?key|cookie/iu;
  const reason = sensitive.test(refusal.message) ? "sensitive refusal withheld" : refusal.message;
  const message = `${args.slice(0, 2).join(" ")} exited ${status}: ${reason}`;
  return new RouterRefusal(message.slice(0, 240), refusal.answer);
}

const completed = z.looseObject({
  kind: z.literal("completed"),
  settlement: z.looseObject({
    stopReason: z.enum(["endTurn", "completed"]),
    detail: z.looseObject({
      output: z.looseObject({ text: z.string() }),
    }),
  }),
});

function promptResult(answer: unknown): unknown {
  return answer && typeof answer === "object" && "prompt" in answer ? answer.prompt : answer;
}

export function requireEcho(answer: unknown, nonce: string): void {
  const result = completed.safeParse(promptResult(answer));
  if (!result.success || !result.data.settlement.detail.output.text.includes(nonce))
    throw new Error("no completed assistant answer echoing the nonce");
}

export function promptOnce(
  ask: Ask,
  folder: string,
  from: SessionRef,
  provider: string,
  model: string | undefined,
  withEffort = false,
): string {
  const fromRef = JSON.stringify(from);
  const nonce = `PREVIEW-${provider.toUpperCase()}-${requestIdentity()}`;
  let session: SessionRef | undefined;
  try {
    const answer = ask([
      "conversation",
      "prompt",
      "--new",
      "--endpoint",
      `${provider}-local`,
      "--mode",
      "auto",
      ...(model ? ["--model", model] : []),
      ...(provider === "codex" || withEffort ? ["--effort", "low"] : []),
      "--access",
      "workspace-write",
      "--cwd",
      folder,
      "--from",
      fromRef,
      "--text",
      `Reply with ONLY: ${nonce}`,
      "--timeout-seconds",
      "80",
    ]);
    const prompt = promptResult(answer);
    if (!prompt || typeof prompt !== "object" || !("target" in prompt))
      throw new Error("missing new session target");
    session = findSession(prompt.target);
    if (!session || session.sessionId === from.sessionId) throw new Error("invalid new target");
    requireEcho(answer, nonce);
    return "assistant echoed the nonce and the session closed";
  } catch (error) {
    if (error instanceof RouterRefusal) session = findSession(error.answer);
    throw error;
  } finally {
    if (session && session.sessionId !== from.sessionId)
      ask(["conversation", "close", "--target", JSON.stringify(session), "--from", fromRef]);
  }
}

export async function boardPost(
  creator: Ask,
  poster: Ask,
  workspaceId: string,
  areaId: string,
): Promise<string> {
  const workspace = ["--workspace-id", workspaceId];
  const thread = creator([
    "thread",
    "create",
    ...workspace,
    "--area-id",
    areaId,
    "--title",
    "Preview cross-Mac post",
    "--body",
    "Mac A opened this thread.",
  ]);
  const id = findString(thread, "threadId") ?? findString(thread, "id");
  if (!id) throw new Error("missing new thread id");
  const target = [...workspace, "--thread-id", id];
  const body = `Mac B without join ${requestIdentity()}`;
  poster(["thread", "post", ...workspace, "--body", body, id]);
  // Only Mac A can distinguish Central delivery from Mac B's local outbox.
  const deadline = runtimeClock.monotonicNow() + 65_000;
  for (;;) {
    const posts = creator(["post", "list", ...target, "--limit", "20"]);
    if (JSON.stringify(posts).includes(body)) return "Mac A read Mac B's post";
    if (runtimeClock.monotonicNow() >= deadline) throw new Error("post never reached Mac A");
    await runtimeClock.delay(1000);
  }
}

async function website(state: ReadyState): Promise<string> {
  const { signInOrigin, organizationId, ownerPersonId } = state.addresses;
  const keys = await fetch(new URL("/api/auth/jwks", signInOrigin), {
    redirect: "manual",
    signal: AbortSignal.timeout(5000),
  });
  if (keys.status !== 200) throw new Error(`JWKS answered ${keys.status}`);
  z.looseObject({ keys: z.array(z.unknown()) }).parse(await keys.json());
  const path = `/api/fleet/organizations/${organizationId}/ws/web-token`;
  const denied = await fetch(new URL(path, signInOrigin), {
    method: "POST",
    headers: { origin: signInOrigin, "content-type": "application/json" },
    body: "{}",
    redirect: "manual",
    signal: AbortSignal.timeout(5000),
  });
  if (![401, 403].includes(denied.status)) throw new Error(`anonymous status ${denied.status}`);
  const storage = state.centralRoot ?? state.stateDirectory;
  const owner = await PreviewOwner.signIn(storage, signInOrigin);
  if (owner.personId !== ownerPersonId) throw new Error("wrong preview owner");
  await owner.post(path, {});
  return `JWKS 200, anonymous ${denied.status}, owner 200`;
}

async function linked(state: ReadyState): Promise<string> {
  const { signInOrigin, organizationId, macs } = state.addresses;
  const storage = state.centralRoot ?? state.stateDirectory;
  const owner = await PreviewOwner.signIn(storage, signInOrigin);
  const link = await CentralLink.open(owner, organizationId);
  try {
    await requireConnected(link, macs, state.binaries.codexRouter.path);
    return "both active in Central and enrolled, connected on their Hosts";
  } finally {
    link.close();
  }
}

async function gateway(state: ReadyState): Promise<string> {
  const address = state.addresses.tui?.gatewaySocket;
  if (!address || address !== join(state.stateDirectory, "tui", "gateway.sock"))
    throw new Error("missing preview gateway socket");
  const live = livingRecords(state.processes);
  for (const role of ["app daemon", "app gateway"])
    if (!live.some((record) => record.role === role)) throw new Error(`${role} stopped`);
  await new Promise<void>((resolve, reject) => {
    const socket = connect(address);
    socket.setTimeout(3000, () => socket.destroy(new Error("gateway timed out")));
    socket.once("error", reject);
    socket.once("connect", () => {
      socket.destroy();
      resolve();
    });
  });
  return "daemon and gateway running, gateway socket accepted a connection";
}

function isolation(state: ReadyState): string {
  const records = [...state.processes, ...descendantsOf(state.processes)];
  const pids = livingRecords(records).map((record) => record.pid);
  const connections = connectionsTo(19742, pids);
  if (connections.length) throw new Error(`${connections.length} connections to 19742`);
  return `zero connections to 19742 from ${pids.length} processes after turns`;
}

export interface LiveStep {
  readonly check: string;
  readonly run: () => string | Promise<string>;
  readonly skip?: string | undefined;
}

export async function runSteps(steps: LiveStep[]): Promise<PreviewRow[]> {
  const rows: PreviewRow[] = [];
  for (const { check, run, skip } of steps) {
    const row = { feature: "live" as const, subject: "preview", check };
    if (skip) {
      rows.push({ ...row, status: "notRun", observed: skip });
      continue;
    }
    const start = runtimeClock.monotonicNow();
    const elapsed = (): number => runtimeClock.monotonicNow() - start;
    try {
      const observed = await run();
      rows.push({ ...row, status: "passed", observed, durationMs: elapsed() });
    } catch (error) {
      const observed = error instanceof Error ? error.message : "check failed";
      rows.push({ ...row, status: "failed", observed, durationMs: elapsed() });
    }
  }
  return rows;
}

export function liveChecks(state: ReadyState): Promise<PreviewRow[]> {
  const { macs, liveClaude, liveAntigravity, workspaceId, areaId, tui } = state.addresses;
  const [mac] = macs;
  const from = {
    endpoint: { serviceId: mac.serviceId, endpointId: "claude-local" },
    sessionId: state.addresses.callerSessionId,
  };
  const lasting = mac.accounts.kind === "lasting";
  const prompt = (
    provider: string,
    model: string | undefined,
    enabled: boolean,
    first = false,
  ) => ({
    check: first ? "antigravity-new-with-effort" : `${provider}-live-prompt`,
    skip: enabled ? undefined : "no test sign-in configured",
    run: () => promptOnce(caller(state, 0), mac.folder, from, provider, model, first),
  });
  return runSteps([
    prompt("claude", "haiku", lasting || !!liveClaude),
    prompt("antigravity", "gemini-4-hydrogen", lasting || !!liveAntigravity),
    prompt("antigravity", "gemini-4-hydrogen", lasting || !!liveAntigravity, true),
    prompt(
      "codex",
      "gpt-6-luna",
      (lasting && existsSync(join(mac.home, ".codex/auth.json"))) || !!state.addresses.liveCodex,
    ),
    prompt("cursor", undefined, lasting && existsSync(join(mac.home, ".cursor/cli-config.json"))),
    { check: "two-mac-linked", run: () => linked(state) },
    {
      check: "board-post-without-join",
      run: () => boardPost(caller(state, 0), caller(state, 1), workspaceId, areaId),
    },
    { check: "website-loopback-smoke", run: () => website(state) },
    {
      check: "tui-gateway-ready",
      skip: tui ? undefined : "no app configured",
      run: () => gateway(state),
    },
    { check: "isolation-zero-19742", run: () => isolation(state) },
  ]);
}
