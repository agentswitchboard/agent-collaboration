import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function monthPrefixedName(name: string): string {
  return `${new Date().toISOString().slice(0, 7)}-${name}-`;
}

/** The errors a sandbox that grants only its own temporary directory reports for `/private/tmp`. */
const deniedParentCodes: ReadonlySet<string> = new Set(["EPERM", "EACCES", "EROFS"]);

/**
 * A fresh directory for a fixture that binds Unix sockets inside it. On Darwin
 * it sits directly under `/private/tmp`, because the per-user `TMPDIR` is long
 * enough to push socket paths past `SUN_LEN`. Where `/private/tmp` is not
 * writable (a sandbox granted only its own `TMPDIR`), it falls back to
 * `TMPDIR`; any other failure is reported as it is.
 */
export function createFixtureDirectory(name: string): string {
  const leaf = monthPrefixedName(name);
  if (process.platform !== "darwin") return mkdtempSync(join(tmpdir(), leaf));
  try {
    return mkdtempSync(join("/private/tmp", leaf));
  } catch (error: unknown) {
    const code = error instanceof Error && "code" in error ? error.code : undefined;
    if (typeof code !== "string" || !deniedParentCodes.has(code)) throw error;
    return mkdtempSync(join(tmpdir(), leaf));
  }
}

/**
 * A fresh directory for a fixture that only holds files, such as a Durable
 * Object persistence root. It honors `TMPDIR` on every platform, so a run that
 * is granted only its own temporary directory can still create it.
 */
export function createFileFixtureDirectory(name: string): string {
  return mkdtempSync(join(tmpdir(), monthPrefixedName(name)));
}
