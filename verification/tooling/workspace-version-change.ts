import { parse as parseToml, TomlDate } from "smol-toml";

/** How the root Cargo.toml changed between the base and head revisions. */
export type WorkspaceManifestChange =
  | { readonly kind: "unchanged" }
  | { readonly kind: "version_only"; readonly baseVersion: string; readonly headVersion: string }
  | { readonly kind: "other" };

/** How Cargo.lock changed between the base and head revisions. */
export type LockfileChange =
  | { readonly kind: "unchanged" }
  | {
      readonly kind: "local_versions_only";
      /** Workspace member name -> its head version, for members whose version changed. */
      readonly changedMemberVersions: ReadonlyMap<string, string>;
      /** Workspace member name -> its base version before the change, when present. */
      readonly changedMemberBaseVersions?: ReadonlyMap<string, string>;
    }
  | { readonly kind: "other" };

type TomlTable = Record<string, unknown>;

function isTable(value: unknown): value is TomlTable {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const prototype: unknown = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

const subMillisecondTemporal = /\d{2}:\d{2}:\d{2}\.\d{4,}/;

function containsTomlDate(value: unknown): boolean {
  if (value instanceof TomlDate) return true;
  if (Array.isArray(value)) return value.some((item) => containsTomlDate(item));
  if (isTable(value)) return Object.values(value).some((entry) => containsTomlDate(entry));
  return false;
}

function hasUnsafeTemporalPrecision(
  baseTable: TomlTable,
  headTable: TomlTable,
  baseText: string,
  headText: string,
): boolean {
  return (
    (containsTomlDate(baseTable) || containsTomlDate(headTable)) &&
    (subMillisecondTemporal.test(baseText) || subMillisecondTemporal.test(headText))
  );
}

function cloneContainer(value: unknown): unknown {
  if (Array.isArray(value)) return value.map((item) => cloneContainer(item));
  if (!isTable(value)) return value;
  const copy = Object.create(null) as TomlTable;
  for (const [key, entry] of Object.entries(value)) {
    Object.defineProperty(copy, key, {
      value: cloneContainer(entry),
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
  return copy;
}

function deepEqual(left: unknown, right: unknown): boolean {
  // Cargo treats NaN floats as unequal under PartialEq, and parseToml preserves
  // TOML integer vs float distinction via BigInt vs Number (`1n !== 1`).
  if (typeof left === "number" && Number.isNaN(left)) return false;
  if (Object.is(left, right)) return true;
  if (left instanceof TomlDate && right instanceof TomlDate) {
    return (
      left.isValid() &&
      right.isValid() &&
      left.isDate() === right.isDate() &&
      left.isTime() === right.isTime() &&
      left.isDateTime() === right.isDateTime() &&
      left.isLocal() === right.isLocal() &&
      left.toISOString() === right.toISOString()
    );
  }
  if (Array.isArray(left) && Array.isArray(right)) {
    return (
      left.length === right.length && left.every((item, index) => deepEqual(item, right[index]))
    );
  }
  if (isTable(left) && isTable(right)) {
    const leftKeys = Object.keys(left);
    if (leftKeys.length !== Object.keys(right).length) return false;
    return leftKeys.every((key) => Object.hasOwn(right, key) && deepEqual(left[key], right[key]));
  }
  return false;
}

function parseTable(text: string): TomlTable | undefined {
  try {
    const parsed: unknown = parseToml(text, { integersAsBigInt: true });
    return isTable(parsed) ? parsed : undefined;
  } catch {
    return undefined;
  }
}

function workspacePackageVersion(manifest: TomlTable): string | undefined {
  const workspace = manifest.workspace;
  if (!isTable(workspace) || !isTable(workspace.package)) return undefined;
  const version = workspace.package.version;
  return typeof version === "string" ? version : undefined;
}

export function memberInheritsWorkspaceVersion(manifestText: string): boolean {
  const manifest = parseTable(manifestText);
  if (manifest === undefined || !isTable(manifest.package)) return false;
  const version = manifest.package.version;
  return isTable(version) && version.workspace === true;
}

/**
 * A manifest change is version-only when the documents are equal after
 * removing `[workspace.package].version`, and that version actually changed.
 */
export function classifyWorkspaceManifestChange(
  baseManifest: string,
  headManifest: string,
): WorkspaceManifestChange {
  const base = parseTable(baseManifest);
  const head = parseTable(headManifest);
  if (base === undefined || head === undefined) return { kind: "other" };
  if (hasUnsafeTemporalPrecision(base, head, baseManifest, headManifest)) return { kind: "other" };
  if (deepEqual(base, head)) return { kind: "unchanged" };
  const baseVersion = workspacePackageVersion(base);
  const headVersion = workspacePackageVersion(head);
  if (baseVersion === undefined || headVersion === undefined || baseVersion === headVersion) {
    return { kind: "other" };
  }
  const withoutVersion = (manifest: TomlTable): TomlTable => {
    const copy = cloneContainer(manifest) as TomlTable;
    const workspace = copy.workspace;
    if (isTable(workspace) && isTable(workspace.package)) delete workspace.package.version;
    return copy;
  };
  return deepEqual(withoutVersion(base), withoutVersion(head))
    ? { kind: "version_only", baseVersion, headVersion }
    : { kind: "other" };
}

/**
 * Compares the whole lock document after removing only the `version` of
 * local workspace members (named members with no `source`). Any other
 * difference — the lock format version, `[[patch.unused]]`, `[metadata]`, an
 * added or removed entry, an external package — is `other`.
 */
export function classifyLockfileChange(
  baseLock: string,
  headLock: string,
  workspaceMemberNames: ReadonlySet<string>,
): LockfileChange {
  const base = parseTable(baseLock);
  const head = parseTable(headLock);
  if (base === undefined || head === undefined) return { kind: "other" };
  if (hasUnsafeTemporalPrecision(base, head, baseLock, headLock)) return { kind: "other" };
  if (deepEqual(base, head)) return { kind: "unchanged" };

  const localVersions = (lock: TomlTable): Map<string, unknown> => {
    const versions = new Map<string, unknown>();
    for (const entry of Array.isArray(lock.package) ? lock.package : []) {
      if (!isTable(entry) || entry.source !== undefined) continue;
      if (typeof entry.name === "string" && workspaceMemberNames.has(entry.name)) {
        versions.set(entry.name, entry.version);
      }
    }
    return versions;
  };
  const withoutLocalVersions = (lock: TomlTable): TomlTable => {
    const copy = cloneContainer(lock) as TomlTable;
    for (const entry of Array.isArray(copy.package) ? copy.package : []) {
      if (!isTable(entry) || entry.source !== undefined) continue;
      if (typeof entry.name === "string" && workspaceMemberNames.has(entry.name)) {
        delete entry.version;
      }
    }
    return copy;
  };
  if (!deepEqual(withoutLocalVersions(base), withoutLocalVersions(head))) return { kind: "other" };

  const baseVersions = localVersions(base);
  const changedMemberVersions = new Map<string, string>();
  const changedMemberBaseVersions = new Map<string, string>();
  for (const [name, headVersion] of localVersions(head)) {
    const baseVersion = baseVersions.get(name);
    if (baseVersion === headVersion) continue;
    if (typeof headVersion !== "string") return { kind: "other" };
    changedMemberVersions.set(name, headVersion);
    if (typeof baseVersion === "string") changedMemberBaseVersions.set(name, baseVersion);
  }
  return { kind: "local_versions_only", changedMemberVersions, changedMemberBaseVersions };
}
