import { readFileSync } from "node:fs";
import { z } from "zod";

/** The guard map names groups G01 through G96; `--all` must witness every one of them. */
export const approvalGuardGroupCount = 96;

const guardIdPattern = /^G(\d{2})$/;

/**
 * One quoted predicate site inside a guard group, removed on its own.
 *
 * A group can quote several sites (a Rust pre-check and the SQL WHERE that backs it, for
 * example). Each site is removed in turn so an outer check never shadows an inner one.
 * A witnessed site may omit `kind`.
 */
const guardRemovalSchema = z
  .strictObject({
    kind: z.literal("witness").optional(),
    site: z.string().min(1),
    file: z.string().min(1),
    find: z.string().min(1),
    replace: z.string(),
    package: z.string().min(1),
    /** `lib` selects the package's unit tests; any other value names an integration target. */
    testTarget: z.string().min(1),
    testSelector: z.string().min(1),
    expectedFailureSignal: z.string().min(1),
    redundancyNote: z.string().min(1).optional(),
  })
  .refine((removal) => removal.find !== removal.replace, {
    message: "a removal must change its anchor",
  });

/**
 * A guard site no test can witness, because removing it leaves every caller's outcome the
 * same: the invariants named in `sealedBy` already decide every input that reaches it.
 *
 * It is never removed and never counts as proven. The runner still requires `find` to occur
 * exactly once in `file`, so the record fails loudly when the code it describes moves.
 */
const sealedSiteSchema = z.strictObject({
  kind: z.literal("sealed"),
  site: z.string().min(1),
  file: z.string().min(1),
  find: z.string().min(1),
  /** The code anchors (`path:lines`) whose invariants seal the site. */
  sealedBy: z.array(z.string().min(1)).min(1),
  rationale: z.string().min(1),
});

const guardSiteSchema = z.union([sealedSiteSchema, guardRemovalSchema]);

const guardGroupSchema = z.strictObject({
  id: z.string().regex(guardIdPattern),
  title: z.string().min(1),
  removals: z.array(guardSiteSchema).min(1),
});

const guardManifestSchema = z.strictObject({
  guardMap: z.string().min(1),
  guards: z.array(guardGroupSchema),
});

export type GuardRemoval = z.infer<typeof guardRemovalSchema>;
export type SealedSite = z.infer<typeof sealedSiteSchema>;
export type GuardSite = GuardRemoval | SealedSite;
export type GuardGroup = z.infer<typeof guardGroupSchema>;
export type GuardManifest = z.infer<typeof guardManifestSchema>;

export function isSealedSite(site: GuardSite): site is SealedSite {
  return site.kind === "sealed";
}

export function guardGroupId(index: number): string {
  return `G${String(index).padStart(2, "0")}`;
}

/** Parses a manifest and refuses duplicate, unordered or duplicate-site guard entries. */
export function parseGuardManifest(value: unknown): GuardManifest {
  const manifest = guardManifestSchema.parse(value);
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
