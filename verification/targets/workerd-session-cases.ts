// Shared driver for the central session service's storage cases in a SQLite
// Durable Object: fixture values, request builders and the case calls, each of
// which reopens the object after an applying request. A test file starts its
// own Central and binds it with `bindSessionCentral`.
import assert from "node:assert/strict";
import { z } from "zod";
import type { WorkerdStorage } from "./workerd-storage.ts";

export const fixtureTime = Date.parse("2026-11-22T10:00:00.000Z");
export const idleEndTime = "2026-11-22T10:10:00.000Z";
export const sessionId = (number: number): string =>
  `019ac1c0-0000-7000-8000-${number.toString(16).padStart(12, "0")}`;
export const fixtureSecret = (seed: number): string => Buffer.alloc(32, seed).toString("base64url");
export const machineId = sessionId(1);
export const enrollmentId = sessionId(2);
export const fixtureWorkspace = sessionId(0x8f0);
export const ordinary = { kind: "ordinary" };
export const operator = { kind: "routerOperator" };
export const initial = { kind: "initial" };
export const crashRecovery = { kind: "crashRecovery" };
export const endCause = { kind: "endedForGood" };

export const jsonSchema = z.json();
export type JsonValue = z.infer<typeof jsonSchema>;

const responseSchema = z.strictObject({
  reply: jsonSchema,
  reads: z.array(
    z.strictObject({ statement: z.enum(["address", "other"]), rowsRead: z.int().nonnegative() }),
  ),
});
export const registeredSchema = z.strictObject({
  result: z.literal("registered"),
  centralSessionId: z.uuidv7(),
  address: z.strictObject({ machineId: z.uuidv7(), sessionId: z.string().min(1) }),
  secret: z.string(),
});

export type SessionResponse = z.infer<typeof responseSchema>;
export type Registered = z.infer<typeof registeredSchema>;

interface RegisterOptions {
  readonly creator?: JsonValue;
  readonly sessionKind?: JsonValue;
  readonly workspaceId?: string | null;
  readonly mode?: JsonValue;
}

export function registerCommand(
  agentSessionId: string,
  candidate: number,
  secretSeed: number,
  options: RegisterOptions = {},
): JsonValue {
  const sessionKind = options.sessionKind ?? ordinary;
  const defaultWorkspace = isDelegate(sessionKind) ? null : fixtureWorkspace;
  return {
    kind: "register",
    request: {
      agentSessionId,
      workspaceId: options.workspaceId === undefined ? defaultWorkspace : options.workspaceId,
      creator: options.creator ?? operator,
      agentProgram: "codex",
      sessionKind,
      mode: options.mode ?? initial,
    },
    candidateId: sessionId(candidate),
    secretSeed,
  };
}

function isDelegate(kind: JsonValue): boolean {
  return z.object({ kind: z.string() }).parse(kind).kind === "delegate";
}

export type EndTarget =
  | {
      readonly kind: "centralId";
      readonly sessionId: string;
      readonly attachmentGeneration?: number;
    }
  | {
      readonly kind: "address";
      readonly agentSessionId: string;
    };

export function endCommand(target: EndTarget): JsonValue {
  const wireTarget: JsonValue =
    target.kind === "centralId"
      ? {
          kind: "centralId",
          sessionId: target.sessionId,
          attachmentGeneration: target.attachmentGeneration ?? 1,
        }
      : { kind: "address", agentSessionId: target.agentSessionId };
  return { kind: "end", request: { target: wireTarget, cause: endCause } };
}

export function authenticateCommand(session: string, secret: string): JsonValue {
  return { kind: "authenticate", sessionId: session, presented: presentedSecret(secret) };
}

export function creator(session: string, presented: JsonValue): JsonValue {
  return { kind: "session", sessionId: session, presented };
}

export function presentedSecret(secret: string): JsonValue {
  return { kind: "secret", secret };
}

export function endedAt(offsetMs: number): string {
  return new Date(fixtureTime + offsetMs).toISOString();
}

let boundCentral: WorkerdStorage | undefined;

/** The Central every case call below goes to, for this test file. */
export function bindSessionCentral(central: WorkerdStorage): void {
  boundCentral = central;
}

export interface CaseOptions {
  readonly now?: number;
  readonly enrollment?: string;
  readonly reopen?: boolean;
  readonly organization?: string;
}

async function fetchCase(
  object: string,
  operation: "sessions" | "crash",
  body: JsonValue,
): Promise<Response> {
  assert.ok(boundCentral !== undefined, "bind a Central before calling a session case");
  return fetch(`${boundCentral.origin}/test-support/storage/${object}/${operation}`, {
    method: "POST",
    headers: { "x-case-migrator": JSON.stringify("sessions") },
    body: JSON.stringify(body),
  });
}

export async function command(
  object: string,
  input: JsonValue,
  options: CaseOptions = {},
): Promise<SessionResponse> {
  const scopedObject = [options.organization ?? sessionId(700), object].join(".");
  const response = await fetchCase(scopedObject, "sessions", {
    machineId,
    enrollmentId: options.enrollment ?? enrollmentId,
    nowMs: options.now ?? fixtureTime,
    command: input,
  });
  assert.equal(response.status, 200, await response.clone().text());
  if (options.reopen ?? true) {
    const crash = await fetchCase(scopedObject, "crash", null);
    assert.equal(crash.ok, false);
    await crash.text();
  }
  return responseSchema.parse(await response.json());
}

export async function register(
  object: string,
  input: JsonValue,
  options: CaseOptions = {},
): Promise<Registered> {
  return registeredSchema.parse((await command(object, input, options)).reply);
}

export async function refusedStoreCommand(
  object: string,
  input: JsonValue,
  failurePattern: RegExp,
  options: Pick<CaseOptions, "now" | "enrollment" | "organization"> = {},
): Promise<void> {
  const scopedObject = [options.organization ?? sessionId(700), object].join(".");
  const response = await fetchCase(scopedObject, "sessions", {
    machineId,
    enrollmentId: options.enrollment ?? enrollmentId,
    nowMs: options.now ?? fixtureTime,
    command: input,
  });
  assert.equal(response.status, 409, await response.clone().text());
  const { failure } = z.strictObject({ failure: z.string() }).parse(await response.json());
  assert.match(failure, failurePattern);
  const crash = await fetchCase(scopedObject, "crash", null);
  assert.equal(crash.ok, false);
  await crash.text();
}

/** Rows the case's service statements read, optionally only the address lookup. */
export function measuredRows(response: SessionResponse, addressOnly = false): number {
  const observations = addressOnly
    ? response.reads.filter(({ statement }) => statement === "address")
    : response.reads;
  assert.ok(observations.length > 0);
  return observations.reduce((total, observation) => total + observation.rowsRead, 0);
}
