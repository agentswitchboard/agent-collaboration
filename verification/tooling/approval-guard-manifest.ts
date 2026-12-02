import { readFileSync } from "node:fs";
import { z } from "zod";

/** The guard map names groups G01 through G96; `--all` must witness every one of them. */
export const approvalGuardGroupCount = 96;

const guardIdPattern = /^G(\d{2})$/;

/** The fields every removed site carries: the anchor, its replacement and the named test. */
const removedSiteFields = {
  site: z.string().min(1),
  file: z.string().min(1),
  find: z.string().min(1),
  replace: z.string(),
  package: z.string().min(1),
  /** `lib` selects the package's unit tests; any other value names an integration target. */
  testTarget: z.string().min(1),
  testSelector: z.string().min(1),
  expectedFailureSignal: z.string().min(1),
};

const anchorChanges = (removal: { find: string; replace: string }) =>
  removal.find !== removal.replace;
const anchorChangeMessage = { message: "a removal must change its anchor" };

/**
 * One quoted predicate site inside a guard group, removed on its own.
 *
 * A group can quote several sites (a Rust pre-check and the SQL WHERE that backs it, for
 * example). Each site is removed in turn so an outer check never shadows an inner one.
 * A witnessed site may omit `kind`.
 */
const witnessedRemovalSchema = z
  .strictObject({
    kind: z.literal("witness").optional(),
    ...removedSiteFields,
    redundancyNote: z.string().min(1).optional(),
  })
  .refine(anchorChanges, anchorChangeMessage);

/**
 * A site removed and witnessed like any other, but only under a fault the production path
 * never produces (a store that does not read its own writes, for example).
 *
 * `faultModelNote` says which fault the witness injects and why production cannot reach it.
 * Its success is reported as `fault_model_proven`, never as `proven`.
 */
const faultModelRemovalSchema = z
  .strictObject({
    kind: z.literal("fault_model_witness"),
    ...removedSiteFields,
    faultModelNote: z.string().min(1),
  })
  .refine(anchorChanges, anchorChangeMessage);

/** `find` must occur exactly once in `file`: the code the seal relies on is still there. */
const sealFileAnchorSchema = z.strictObject({
  file: z.string().min(1),
  find: z.string().min(1),
});

/**
 * `pattern` must occur exactly `expectedCount` times across every `.rs` file under
 * `directory`: a new caller or emitter changes the count and breaks the seal.
 */
const sealDirectoryCountSchema = z.strictObject({
  directory: z.string().min(1),
  pattern: z.string().min(1),
  expectedCount: z.number().int().min(1),
});

const sealCheckSchema = z.union([sealFileAnchorSchema, sealDirectoryCountSchema]);

/**
 * A guard site no test can witness, because removing it leaves every caller's outcome the
 * same: the invariants named in `sealedBy` already decide every input that reaches it.
 *
 * It is never removed and never counts as proven. The runner requires `find` to occur
 * exactly once in `file` and every `sealedBy` check to hold, so the record fails loudly
 * when the code it describes, or the code that seals it, moves or gains a caller.
 */
const sealedSiteSchema = z.strictObject({
  kind: z.literal("sealed"),
  site: z.string().min(1),
  file: z.string().min(1),
  find: z.string().min(1),
  sealedBy: z.array(sealCheckSchema).min(1),
  rationale: z.string().min(1),
});

const guardSiteSchema = z.union([
  sealedSiteSchema,
  faultModelRemovalSchema,
  witnessedRemovalSchema,
]);

const guardGroupSchema = z.strictObject({
  id: z.string().regex(guardIdPattern),
  title: z.string().min(1),
  removals: z.array(guardSiteSchema).min(1),
});

const guardManifestSchema = z.strictObject({
  guardMap: z.string().min(1),
  guards: z.array(guardGroupSchema),
});

export type WitnessedRemoval = z.infer<typeof witnessedRemovalSchema>;
export type FaultModelRemoval = z.infer<typeof faultModelRemovalSchema>;
/** A site the runner removes and runs against its named test. */
export type GuardRemoval = WitnessedRemoval | FaultModelRemoval;
export type SealFileAnchor = z.infer<typeof sealFileAnchorSchema>;
export type SealDirectoryCount = z.infer<typeof sealDirectoryCountSchema>;
export type SealCheck = SealFileAnchor | SealDirectoryCount;
export type SealedSite = z.infer<typeof sealedSiteSchema>;
export type GuardSite = GuardRemoval | SealedSite;
export type GuardGroup = z.infer<typeof guardGroupSchema>;
export type GuardManifest = z.infer<typeof guardManifestSchema>;

export function isSealedSite(site: GuardSite): site is SealedSite {
  return site.kind === "sealed";
}

export function isFaultModelRemoval(site: GuardSite): site is FaultModelRemoval {
  return site.kind === "fault_model_witness";
}

export function isDirectoryCount(check: SealCheck): check is SealDirectoryCount {
  return "directory" in check;
}

export function guardGroupId(index: number): string {
  return `G${String(index).padStart(2, "0")}`;
}

/** A signal shorter than this cannot name a specific counterexample. */
const minimumSignalLength = 12;
/** An assertion operand shorter than this (`left: 3`) can match an unrelated assertion. */
const minimumOperandLength = 16;

/**
 * Why an expected failure signal cannot pin its counterexample, or `undefined` when it can.
 *
 * A panic location moves with every edit to the test and names no failure; a short
 * `left:`/`right:` value such as `left: 3` can match an unrelated assertion in the same test;
 * a very short signal can match almost anything. A signal must name the failure the test
 * asserts: its message, or a complete typed value.
 */
export function vagueSignalReason(signal: string): string | undefined {
  const trimmed = signal.trim();
  if (/^[\w./-]+\.rs:\d+(:\d+)?$/.test(trimmed)) return "is only a panic location";
  const operand = /^(?:left|right):\s*(.*)$/.exec(trimmed)?.[1];
  if (operand !== undefined && operand.length < minimumOperandLength)
    return "is only a short assertion operand";
  if (trimmed.length < minimumSignalLength) return "is too short to name a counterexample";
  return undefined;
}

/** Every witnessed site whose expected signal is vague, as `G01 site: reason` lines. */
export function vagueSignals(manifest: GuardManifest): string[] {
  return manifest.guards.flatMap((guard) =>
    guard.removals.flatMap((removal) => {
      if (isSealedSite(removal)) return [];
      const reason = vagueSignalReason(removal.expectedFailureSignal);
      return reason === undefined
        ? []
        : [`${guard.id} ${removal.site}: "${removal.expectedFailureSignal}" ${reason}`];
    }),
  );
}

/**
 * Parses a manifest and refuses duplicate, unordered or duplicate-site guard entries and
 * vague expected failure signals.
 */
export function parseGuardManifest(value: unknown): GuardManifest {
  const manifest = guardManifestSchema.parse(value);
  const vague = vagueSignals(manifest);
  if (vague.length > 0)
    throw new Error(
      `expected failure signals must name their counterexample:\n${vague.join("\n")}`,
    );
  let previous = 0;
  for (const guard of manifest.guards) {
    const number = Number(guardIdPattern.exec(guard.id)?.[1]);
    if (number < 1 || number > approvalGuardGroupCount)
      throw new Error(`${guard.id} is outside G01-G${approvalGuardGroupCount}`);
    if (number <= previous) throw new Error(`${guard.id} is duplicated or out of order`);
    previous = number;
    const sites = new Set<string>();
    for (const removal of guard.removals) {
      if (sites.has(removal.site)) throw new Error(`${guard.id} repeats site "${removal.site}"`);
      sites.add(removal.site);
    }
  }
  return manifest;
}

export function loadGuardManifest(path: string): GuardManifest {
  return parseGuardManifest(JSON.parse(readFileSync(path, "utf8")));
}

/** The guard ids the manifest does not yet cover. */
export function missingGuardIds(manifest: GuardManifest): string[] {
  const present = new Set(manifest.guards.map((guard) => guard.id));
  return Array.from({ length: approvalGuardGroupCount }, (_, index) =>
    guardGroupId(index + 1),
  ).filter((id) => !present.has(id));
}

/** Selects the requested groups, refusing unknown ids and incomplete `--all` runs. */
export function selectGuards(
  manifest: GuardManifest,
  selection: { readonly kind: "all" } | { readonly kind: "ids"; readonly ids: readonly string[] },
): GuardGroup[] {
  if (selection.kind === "all") {
    const missing = missingGuardIds(manifest);
    if (missing.length > 0)
      throw new Error(`--all needs every guard group; missing ${missing.join(",")}`);
    return manifest.guards;
  }
  const byId = new Map(manifest.guards.map((guard) => [guard.id, guard]));
  return selection.ids.map((id) => {
    const guard = byId.get(id);
    if (guard === undefined) throw new Error(`${id} is not in the manifest`);
    return guard;
  });
}
