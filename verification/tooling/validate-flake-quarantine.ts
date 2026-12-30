import { readFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { z } from "zod";

const utcTimestamp = z
  .string()
  .regex(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z$/u)
  .refine((value) => {
    const ms = Date.parse(value);
    return Number.isFinite(ms) && new Date(ms).toISOString().slice(0, 19) === value.slice(0, 19);
  }, "Expected a valid UTC timestamp");
const entrySchema = z
  .object({
    id: z.string().regex(/^[a-z0-9][a-z0-9._-]{2,63}$/u),
    crate: z.string().regex(/^[a-z0-9][a-z0-9_-]{0,63}$/u),
    test: z.string().regex(/^[A-Za-z0-9_:.-]{1,256}$/u),
    reason: z.string().trim().min(10).max(300),
    cause: z.string().trim().min(10).max(300),
    issueUrl: z
      .string()
      .regex(
        /^https:\/\/(?:github\.com\/agentswitchboard\/agent-collaboration\/issues\/\d+|linear\.app\/[a-z0-9-]+\/issue\/[A-Z][A-Z0-9]*-\d+)$/u,
      ),
    approvedByLead: z.string().trim().min(3).max(120),
    addedAt: utcTimestamp,
    expiresAt: utcTimestamp,
  })
  .strict();
type Entry = z.infer<typeof entrySchema>;
const quarantineSchema = z
  .object({ version: z.literal(1), entries: z.array(entrySchema) })
  .strict();
const maxDurationMs = 14 * 24 * 60 * 60 * 1000;
const allowedQuarantineCrates = new Set([
  "agent-session-tui",
  "agent-router-quota-tui",
  "agent-collaboration-tui",
]);
const protectedSegments = new Set([
  "lost_message",
  "lost_messages",
  "message_loss",
  "message_delivery",
  "message_deliveries",
  "message_settlement",
  "outbox",
  "outboxes",
  "mail",
  "receipt",
  "receipts",
  "durable",
  "durability",
  "interrupt",
  "interrupts",
  "interrupted",
  "interrupting",
  "interruption",
  "stop",
  "stops",
  "stopped",
  "stopping",
  "cancel",
  "cancels",
  "canceled",
  "cancelled",
  "canceling",
  "cancelling",
  "cancellation",
  "abort",
  "aborts",
  "aborted",
  "aborting",
  "revoke",
  "revokes",
  "revoked",
  "revoking",
  "revocation",
  "approval",
  "approvals",
  "approve",
  "approves",
  "approved",
  "approving",
  "auth",
  "authentication",
  "authenticated",
  "authenticate",
  "authenticates",
  "authenticating",
  "authorize",
  "authorizes",
  "authorized",
  "authorizing",
  "authorization",
  "reject",
  "rejects",
  "rejected",
  "rejecting",
  "rejection",
  "signin",
  "sign_in",
  "passkey",
  "passkeys",
  "webauthn",
  "dpop",
  "keychain",
  "secret",
  "secrets",
  "custody",
  "mldsa",
  "ml_dsa",
  "mlkem",
  "ml_kem",
  "pq2",
  "tls",
  "mtls",
  "pin",
  "pins",
  "pinned",
  "pinning",
  "crypto",
  "cryptographic",
  "webcrypto",
  "refuse",
  "refuses",
  "refused",
  "refusing",
  "deny",
  "denies",
  "denied",
  "denying",
  "denial",
  "denials",
  "unauthorized",
  "fail_closed",
  "fails_closed",
  "failed_closed",
  "failing_closed",
  "refusal",
  "refusals",
  "security",
  "permission",
  "permissions",
  "boundary",
  "boundaries",
  "migration",
  "migrations",
  "migrate",
  "migrates",
  "migrated",
  "migrating",
  "upgrade",
  "upgrades",
  "upgraded",
  "upgrading",
  "rollback",
  "rollbacks",
  "schema",
  "schemas",
  "corrupt",
  "corrupted",
  "corruption",
  "recovery",
  "recover",
  "recovers",
  "recovered",
  "recovering",
  "reopen",
  "reopens",
  "reopened",
  "reopening",
  "persist",
  "persists",
  "persisted",
  "persisting",
  "persistence",
]);

function isProtectedTest(name: string): boolean {
  const segments = name.toLowerCase().split(/(?:::|[_./-])+/u);
  return segments.some(
    (segment, index) =>
      protectedSegments.has(segment) || protectedSegments.has(segment + "_" + segments[index + 1]),
  );
}

export function validateFlakeQuarantine(raw: unknown, nowMs: number): readonly Entry[] {
  if (!Number.isFinite(nowMs)) throw new Error("Invalid quarantine clock");
  const { entries } = quarantineSchema.parse(raw);
  const ids = new Set<string>();
  const tests = new Set<string>();
  for (const entry of entries) {
    const key = entry.crate + "/" + entry.test;
    if (!allowedQuarantineCrates.has(entry.crate))
      throw new Error(key + " is in a protected crate and cannot be quarantined");
    if (isProtectedTest(entry.test))
      throw new Error(key + " protects a core invariant and cannot be quarantined");
    if (ids.has(entry.id)) throw new Error("Duplicate quarantine id " + entry.id);
    if (tests.has(key)) throw new Error("Duplicate quarantine test " + key);
    ids.add(entry.id);
    tests.add(key);
    const expires = Date.parse(entry.expiresAt);
    const addedAt = Date.parse(entry.addedAt);
    const duration = expires - addedAt;
    if (duration <= 0 || duration > maxDurationMs)
      throw new Error(entry.id + " must expire within 14 days after addition");
    if (nowMs < addedAt) throw new Error(entry.id + ": addedAt is in the future");
    if (nowMs > expires) throw new Error("Expired quarantine " + entry.id);
  }
  return entries;
}

export function loadAndValidateFlakeQuarantine(
  nowMs: number,
  file: string | URL = new URL("./flake-quarantine.json", import.meta.url),
) {
  return validateFlakeQuarantine(JSON.parse(readFileSync(file, "utf8")), nowMs);
}

export function buildNextestIncludeFilter(entries: readonly Entry[]): string {
  return entries
    .map((entry) => "(package(=" + entry.crate + ") & test(=" + entry.test + "))")
    .sort()
    .join(" | ");
}
export function buildNextestExcludeFilter(entries: readonly Entry[]): string {
  const include = buildNextestIncludeFilter(entries);
  return include ? "not (" + include + ")" : "";
}

if (import.meta.main) {
  try {
    const { values } = parseArgs({ options: { file: { type: "string" } } });
    const entries = loadAndValidateFlakeQuarantine(Date.now(), values.file);
    console.log("Validated quarantine entries:", entries.length);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
