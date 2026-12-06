import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function monthPrefixedName(name: string): string {
  return `${new Date().toISOString().slice(0, 7)}-${name}-`;
}

/**
 * A fresh directory for a fixture that binds Unix sockets inside it. On Darwin
 * it sits directly under `/private/tmp`, because the per-user `TMPDIR` is long
 * enough to push socket paths past `SUN_LEN`. Socket fixtures on Darwin
 * therefore require a short, writable `/private/tmp` parent: their relative
 * socket paths (such as `agent-communication/control.sock`) exceed `SUN_LEN`
 * under a long task `TMPDIR`, so there is deliberately no `TMPDIR` fallback.
 * Where `/private/tmp` is not writable, creation fails with that error rather
 * than a later, misleading bind failure.
 */
export function createFixtureDirectory(name: string): string {
  const parent = process.platform === "darwin" ? "/private/tmp" : tmpdir();
  return mkdtempSync(join(parent, monthPrefixedName(name)));
}

/**
 * A fresh directory for a fixture that only holds files, such as a Durable
 * Object persistence root. It honors `TMPDIR` on every platform, so a run that
 * is granted only its own temporary directory can still create it.
 */
export function createFileFixtureDirectory(name: string): string {
  return mkdtempSync(join(tmpdir(), monthPrefixedName(name)));
}
