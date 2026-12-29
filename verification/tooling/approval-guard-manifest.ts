import { readFileSync } from "node:fs";
import { z } from "zod";

/** The guard map names groups G01 through G96; `--all` must witness every one of them. */
export const approvalGuardGroupCount = 96;

const guardIdPattern = /^G(\d{2})$/;

/**
 * A Workerd witness run with `node --test` against the `test-support` Worker bundle rebuilt
 * from the mutated scratch source under real workerd. `testFile` is relative to the
 * repository root; `testName` must match exactly one case.
 *
 * The case must fail on an assertion (`ERR_ASSERTION`), and `expectedFailureIn` says how
 * that assertion is recognised:
 * - `assertionMessage` (the default): the assertion's own message begins with
 *   `expectedFailureSignal`. The comparison Node appends to a message, the operands and the
 *   stack are not read.
 * - `assertionOperands`: an assertion written without a message (such as `deepStrictEqual`)
 *   is named by both of its values, each in its own YAML field as the TAP reporter prints it:
 *   `expectedFailureSignal` in the `expected:` lines (the outcome the guard must produce) and
 *   `expectedActualSignal` in the `actual:` lines (the counterexample the removal lets
 *   through). Another result failing the same comparison is not the guard's counterexample.
 */
const workerdNodeMessageWitnessSchema = z.strictObject({
  testFile: z.string().min(1),
  testName: z.string().min(1),
  expectedFailureSignal: z.string().min(1),
  expectedFailureIn: z.literal("assertionMessage").default("assertionMessage"),
});

const workerdNodeOperandWitnessSchema = z.strictObject({
  testFile: z.string().min(1),
  testName: z.string().min(1),
  expectedFailureIn: z.literal("assertionOperands"),
  expectedFailureSignal: z.string().min(1),
  expectedActualSignal: z.string().min(1),
});

const workerdNodeWitnessSchema = z.union([
  workerdNodeOperandWitnessSchema,
  workerdNodeMessageWitnessSchema,
]);

/**
 * A Workerd witness that is one Rust integration test driving the rebuilt bundles under real
 * workerd through its bridge (the Central object's own approval transactions, which the node
 * witness object does not reach). `features` are the package features the test needs.
 */
const workerdNextestWitnessSchema = z.strictObject({
  package: z.string().min(1),
  testTarget: z.string().min(1),
  testSelector: z.string().min(1),
  features: z.array(z.string().min(1)).min(1),
  expectedFailureSignal: z.string().min(1),
});

/** The Workerd witness for a removed site: one node case or one Rust test, run alone. */
const workerdWitnessSchema = z.union([workerdNodeWitnessSchema, workerdNextestWitnessSchema]);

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
  /** Present when the site is also witnessed on the Workerd host (`--host workerd`). */
  workerd: workerdWitnessSchema.optional(),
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

/**
 * A guard in the Workerd host's own approval transaction code (the Durable Object
 * transaction owner and statement store). It is not in the shared guard map, has no native
 * witness, and is proven only by its Workerd witness.
 */
const workerdHostRemovalSchema = z
  .strictObject({
    site: z.string().min(1),
    file: z.string().min(1),
    find: z.string().min(1),
    replace: z.string(),
    workerd: workerdWitnessSchema,
  })
  .refine(anchorChanges, anchorChangeMessage);

const workerdHostGuardIdPattern = /^W(\d{2})$/;

const workerdHostGuardSchema = z.strictObject({
  id: z.string().regex(workerdHostGuardIdPattern),
  title: z.string().min(1),
  removals: z.array(workerdHostRemovalSchema).min(1),
});

const guardManifestSchema = z.strictObject({
  guardMap: z.string().min(1),
  guards: z.array(guardGroupSchema),
  workerdHostGuards: z.array(workerdHostGuardSchema).optional(),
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
export type WorkerdWitness = z.infer<typeof workerdWitnessSchema>;
export type WorkerdNodeWitness = z.infer<typeof workerdNodeWitnessSchema>;
export type WorkerdNextestWitness = z.infer<typeof workerdNextestWitnessSchema>;

export function isNextestWorkerdWitness(witness: WorkerdWitness): witness is WorkerdNextestWitness {
  return "package" in witness;
}
export type WorkerdHostRemoval = z.infer<typeof workerdHostRemovalSchema>;
export type WorkerdHostGuard = z.infer<typeof workerdHostGuardSchema>;

/** One site the Workerd host run removes, from a shared group or a Workerd host group. */
export interface WorkerdSite {
  readonly groupId: string;
  readonly title: string;
  readonly site: string;
  readonly file: string;
  readonly find: string;
  readonly replace: string;
  readonly witness: WorkerdWitness;
}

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
  const vagueOne = (id: string, site: string, signal: string, host: string): string[] => {
    const reason = vagueSignalReason(signal);
    return reason === undefined ? [] : [`${id} ${site}${host}: "${signal}" ${reason}`];
  };
  const vagueWorkerd = (id: string, site: string, witness: WorkerdWitness): string[] => [
    ...vagueOne(id, site, witness.expectedFailureSignal, " (workerd)"),
    ...("expectedActualSignal" in witness
      ? vagueOne(id, site, witness.expectedActualSignal, " (workerd actual)")
      : []),
  ];
  const shared = manifest.guards.flatMap((guard) =>
    guard.removals.flatMap((removal) => {
      if (isSealedSite(removal)) return [];
      return [
        ...vagueOne(guard.id, removal.site, removal.expectedFailureSignal, ""),
        ...(removal.workerd === undefined
          ? []
          : vagueWorkerd(guard.id, removal.site, removal.workerd)),
      ];
    }),
  );
  const hostOnly = (manifest.workerdHostGuards ?? []).flatMap((guard) =>
    guard.removals.flatMap((removal) => vagueWorkerd(guard.id, removal.site, removal.workerd)),
  );
  return [...shared, ...hostOnly];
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
  let previousHostGuard = 0;
  for (const guard of manifest.workerdHostGuards ?? []) {
    const number = Number(workerdHostGuardIdPattern.exec(guard.id)?.[1]);
    if (number <= previousHostGuard) throw new Error(`${guard.id} is duplicated or out of order`);
    previousHostGuard = number;
    const sites = new Set<string>();
    for (const removal of guard.removals) {
      if (sites.has(removal.site)) throw new Error(`${guard.id} repeats site "${removal.site}"`);
      sites.add(removal.site);
    }
  }
  return manifest;
}

/** Every site of `guard` that names a Workerd witness, in manifest order. */
function workerdSitesOf(guard: GuardGroup | WorkerdHostGuard): WorkerdSite[] {
  return guard.removals.flatMap((removal) =>
    "kind" in removal && removal.kind === "sealed"
      ? []
      : removal.workerd === undefined
        ? []
        : [
            {
              groupId: guard.id,
              title: guard.title,
              site: removal.site,
              file: removal.file,
              find: removal.find,
              replace: removal.replace,
              witness: removal.workerd,
            },
          ],
  );
}

/**
 * The sites a `--host workerd` run removes: every Workerd-witnessed site of the selected
 * shared and Workerd host groups. A selected group with no Workerd witness is refused, so a
 * run never reports a group as covered on Workerd that it did not touch there.
 */
export function selectWorkerdSites(
  manifest: GuardManifest,
  selection: { readonly kind: "all" } | { readonly kind: "ids"; readonly ids: readonly string[] },
): WorkerdSite[] {
  const groups: (GuardGroup | WorkerdHostGuard)[] = [
    ...manifest.guards,
    ...(manifest.workerdHostGuards ?? []),
  ];
  if (selection.kind === "all") return groups.flatMap(workerdSitesOf);
  const byId = new Map(groups.map((guard) => [guard.id, guard]));
  return selection.ids.flatMap((id) => {
    const guard = byId.get(id);
    if (guard === undefined) throw new Error(`${id} is not in the manifest`);
    const sites = workerdSitesOf(guard);
    if (sites.length === 0) throw new Error(`${id} has no Workerd witness`);
    return sites;
  });
}

export function loadGuardManifest(path: string): GuardManifest {
  return parseGuardManifest(JSON.parse(readFileSync(path, "utf8")));
}

/**
 * How many sites (witnessed, fault-model and sealed) each guard group must declare for an
 * `--all` run, reconciled predicate by predicate against the guard map.
 *
 * It lives apart from the manifest so that dropping a site from the manifest, or the
 * manifest losing one, fails `--all` admission instead of shrinking what is proven. A change
 * to a group's sites must change this inventory in the same reviewed diff.
 */
export const approvalGuardSiteInventory: Readonly<Record<string, number>> = {
  G01: 1,
  G02: 2,
  G03: 3,
  G04: 1,
  G05: 1,
  G06: 2,
  G07: 4,
  G08: 1,
  G09: 2,
  G10: 5,
  G11: 1,
  G12: 4,
  // D120 retired held calls: G13, G18, G21, G22, G23, G40, G47 and G64 lost their family sites.
  G13: 1,
  G14: 2,
  // #745 (3394b156e) retired all 14 G15 count predicates and the run cap.
  G16: 2,
  G17: 1,
  G18: 1,
  G19: 4,
  G20: 1,
  G21: 1,
  G22: 2,
  G23: 2,
  G24: 4,
  G25: 2,
  G26: 3,
  G27: 1,
  G28: 3,
  G29: 11,
  G30: 2,
  G31: 2,
  G32: 4,
  G33: 7,
  G34: 3,
  G35: 1,
  G36: 1,
  G37: 2,
  G38: 2,
  G39: 6,
  G40: 2,
  G41: 4,
  G42: 8,
  G43: 3,
  G44: 1,
  G45: 2,
  G46: 9,
  G47: 2,
  G48: 4,
  G49: 1,
  G50: 1,
  G51: 1,
  G52: 7,
  G53: 2,
  G54: 1,
  G55: 7,
  G56: 11,
  G57: 12,
  G58: 3,
  G59: 4,
  G60: 7,
  G61: 8,
  G62: 7,
  G63: 4,
  G64: 2,
  G65: 5,
  G66: 2,
  G67: 1,
  G68: 4,
  G69: 3,
  G70: 4,
  G71: 2,
  G72: 1,
  G73: 4,
  G74: 3,
  G75: 1,
  G76: 2,
  G77: 2,
  G78: 3,
  G79: 3,
  G80: 5,
  G81: 5,
  G82: 5,
  G83: 4,
  G84: 3,
  G85: 12,
  G86: 1,
  G87: 2,
  G88: 5,
  G89: 2,
  G90: 4,
  G91: 3,
  G92: 9,
  G93: 9,
  G94: 1,
  G95: 2,
  G96: 17,
};

/** The sites an `--all` run must witness or seal in total. */
export function inventorySiteCount(inventory: Readonly<Record<string, number>>): number {
  return Object.values(inventory).reduce((sum, count) => sum + count, 0);
}

/** Every group whose declared site count differs from the inventory, as readable lines. */
export function inventoryMismatches(
  manifest: GuardManifest,
  inventory: Readonly<Record<string, number>>,
): string[] {
  const declared = new Map(manifest.guards.map((guard) => [guard.id, guard.removals.length]));
  const ids = [...new Set([...Object.keys(inventory), ...declared.keys()])].sort();
  return ids.flatMap((id) => {
    const expected = inventory[id];
    const found = declared.get(id) ?? 0;
    return expected === found
      ? []
      : [`${id} declares ${found} sites; the inventory expects ${expected ?? 0}`];
  });
}

/** The guard ids the manifest does not yet cover. */
export function missingGuardIds(manifest: GuardManifest): string[] {
  const present = new Set(manifest.guards.map((guard) => guard.id));
  return Object.keys(approvalGuardSiteInventory).filter((id) => !present.has(id));
}

/**
 * Selects the requested groups, refusing unknown ids and incomplete `--all` runs: an `--all`
 * run needs every group, each declaring exactly the sites the inventory expects.
 */
export function selectGuards(
  manifest: GuardManifest,
  selection: { readonly kind: "all" } | { readonly kind: "ids"; readonly ids: readonly string[] },
  inventory: Readonly<Record<string, number>> = approvalGuardSiteInventory,
): GuardGroup[] {
  if (selection.kind === "all") {
    const missing = missingGuardIds(manifest);
    if (missing.length > 0)
      throw new Error(`--all needs every guard group; missing ${missing.join(",")}`);
    const mismatches = inventoryMismatches(manifest, inventory);
    if (mismatches.length > 0)
      throw new Error(
        `--all needs the full site inventory of ${inventorySiteCount(inventory)} sites:\n${mismatches.join("\n")}`,
      );
    return manifest.guards;
  }
  const byId = new Map(manifest.guards.map((guard) => [guard.id, guard]));
  return selection.ids.map((id) => {
    const guard = byId.get(id);
    if (guard === undefined) throw new Error(`${id} is not in the manifest`);
    return guard;
  });
}
