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
const protectedCrates = new Set([
  "fleet-approvals",
  "fleet-mail",
  "fleet-signin",
  "fleet-actor-identity",
  "fleet-machine-login",
  "fleet-storage-schema",
  "codex-router-secret-store",
  "switchboard-credentials-store",
  "switchboard-machine-core-store",
  "switchboard-account-store",
  "switchboard-session-store",
  "switchboard-session-log",
  "codex-router-state",
  "workspace-architecture-check",
  "switchboard-central-link",
  "central-person-link-client",
]);
const protectedSegments = new Set([
  "lost_message",
  "message_loss",
  "message_delivery",
  "message_settlement",
  "outbox",
  "mail",
  "receipt",
  "durable",
  "interrupt",
  "stop",
  "cancel",
  "abort",
  "revoke",
  "revocation",
  "approval",
  "approvals",
  "auth",
  "authorize",
  "authorization",
  "signin",
  "sign_in",
  "passkey",
  "webauthn",
  "dpop",
  "keychain",
  "secret",
  "custody",
  "mldsa",
  "ml_dsa",
  "pq2",
  "tls",
  "pin",
  "refusal",
  "security",
  "permission",
  "boundary",
  "boundaries",
  "migration",
  "migrations",
  "upgrade",
  "upgrades",
  "rollback",
  "schema",
  "corrupt",
  "recovery",
  "reopen",
  "persist",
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
    if (protectedCrates.has(entry.crate) || isProtectedTest(entry.test))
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
