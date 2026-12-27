import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { z } from "zod";
import { decodeAuthoredJson } from "../exact-json.ts";
import {
  featureNameSchema,
  type CheckRow,
  type FeatureReport,
  type FeatureName,
} from "../observations/features/report.ts";

export type RouterFeatureName = FeatureName;
export const commitSchema = z.string().regex(/^[0-9a-f]{40}$/u);
export const versionSchema = z
  .string()
  .regex(/^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[\w.-]+)?(?:\+[\w.-]+)?$/u);
const digest = z.string().regex(/^[0-9a-f]{128}$/u);
export const nonblank = z.string().refine((value) => value.trim().length > 0);
const timestamp = z.iso.datetime({ offset: true });
const status = z.enum(["passed", "failed", "notRun"]);
export const stagingHostSchema = z.enum(["cloudflare", "self-hosted-tokio-node"]);
export type StagingHost = z.infer<typeof stagingHostSchema>;
export const switchboardFeatureNameSchema = z.enum([
  "sign-in",
  "approvals",
  "people",
  "machines",
  "boards",
  "assistant",
]);
export type SwitchboardFeatureName = z.infer<typeof switchboardFeatureNameSchema>;

export const prMetadataSchema = z.strictObject({
  number: z.int().positive(),
  title: nonblank,
  body: z.string(),
  mergeCommit: z.strictObject({ oid: commitSchema }).nullable(),
});
export const changedPrEntrySchema = z.strictObject({
  commitSha: commitSchema,
  subject: z.string(),
  number: z.int().positive().nullable(),
  metadata: prMetadataSchema.nullable(),
  ticket: nonblank.nullable(),
  journeysTouched: nonblank.nullable(),
  changedPaths: z.array(nonblank),
  versionBumpOnly: z.array(nonblank),
});
export type ChangedPrEntry = z.infer<typeof changedPrEntrySchema>;
const rangeSchema = z.strictObject({
  sinceSha: commitSchema,
  untilSha: commitSchema,
  commits: z.array(changedPrEntrySchema),
  changedPaths: z.array(nonblank),
  hasProductChanges: z.boolean(),
});
export const releaseChangesReportSchema = z.strictObject({
  schemaVersion: z.literal(1),
  router: rangeSchema,
  switchboard: rangeSchema,
  requiredRouterJourneys: z.array(featureNameSchema),
  requiredSwitchboardFeatures: z.array(switchboardFeatureNameSchema),
  switchboardTouchesRouterCoupledPaths: z.boolean(),
  requiresDualHostStagingParity: z.boolean(),
  warnings: z.array(nonblank),
});
export type ReleaseChangesReport = z.infer<typeof releaseChangesReportSchema>;

// T-0270 owns these interfaces. Its report writer has no runtime parser.
const routerRowSchema = z.strictObject({
  feature: featureNameSchema,
  subject: nonblank,
  check: nonblank,
  status,
  observed: z.string(),
}) satisfies z.ZodType<CheckRow>;
export const featureReportSchema = z.strictObject({
  target: nonblank,
  routerVersion: nonblank,
  startedAt: timestamp,
  endedAt: timestamp,
  rows: z.array(routerRowSchema),
}) satisfies z.ZodType<FeatureReport>;
export const personRowSchema = z.strictObject({
  feature: z.literal("person"),
  subject: z.literal("switchboard"),
  check: switchboardFeatureNameSchema,
  status,
  observed: nonblank,
});
export const switchboardPersonReportSchema = z.strictObject({
  target: nonblank,
  switchboardCommit: commitSchema,
  rows: z.array(personRowSchema).min(1),
});
export type SwitchboardPersonReport = z.infer<typeof switchboardPersonReportSchema>;
const inode = z.string().regex(/^\d+$/u);
export const buildReceiptSchema = z.strictObject({
  schemaVersion: z.literal(1),
  routerCommit: commitSchema,
  routerDirty: z.boolean(),
  routerVersion: versionSchema,
  routerBinaryPath: nonblank,
  routerBinaryInode: inode,
  expectedRouterBinarySha512: digest,
  cliBinaryPath: nonblank,
  cliBinaryInode: inode,
  cliBinarySha512: digest,
  recordedAt: timestamp,
});
export type BuildReceipt = z.infer<typeof buildReceiptSchema>;

export const reportProvenanceSchema = z.strictObject({
  schemaVersion: z.literal(1),
  target: nonblank,
  stagingHost: stagingHostSchema,
  targetOrigin: z.url(),
  centralOrigin: z.url(),
  routerCommit: commitSchema,
  routerDirty: z.boolean(),
  routerVersion: versionSchema,
  runningHostBinarySha512: digest,
  expectedRouterBinarySha512: digest,
  cliBinarySha512: digest,
  switchboardCommit: commitSchema,
  switchboardDirty: z.boolean(),
  reportSha512: digest,
  switchboardReportSha512: digest.optional(),
  recordedAt: timestamp,
  otherMacReceipt: nonblank.optional(),
  workerDeployReceipt: nonblank.optional(),
  externalVerificationLimits: z.array(nonblank).min(3),
});
export type ReportProvenance = z.infer<typeof reportProvenanceSchema>;

export const programs = ["Claude", "Codex", "Cursor", "Antigravity"] as const;
const waiver = z.strictObject({
  commitSha: commitSchema,
  ownerQuote: z.string().trim().min(10),
  decidedAt: timestamp,
  sessionId: nonblank,
});
const checkIdentity = {
  feature: z.union([featureNameSchema, z.literal("person")]),
  subject: nonblank,
  check: nonblank,
};
const exceptionSchema = z.discriminatedUnion("kind", [
  waiver.extend({ kind: z.literal("ownerWaiverCheck"), ...checkIdentity }),
  waiver.extend({
    kind: z.literal("ownerWaiverProgram"),
    program: z.enum(programs),
    feature: featureNameSchema,
  }),
  waiver.extend({
    kind: z.literal("ownerWaiverDualHostParity"),
    switchboardCommitSha: commitSchema,
  }),
  z.strictObject({
    kind: z.literal("knownProductionFailure"),
    ...checkIdentity,
    commitSha: commitSchema,
    prodCommitSha: commitSchema,
    ticketId: z.string().regex(/^T-\d{4,}$/u),
    prodObserved: nonblank,
    releaseDoesNotClaimFix: z.literal(true),
  }),
]);
export const promotionExceptionsFileSchema = z.strictObject({
  exceptions: z.array(exceptionSchema),
});
export type PromotionExceptionsFile = z.infer<typeof promotionExceptionsFileSchema>;
const disclosures = {
  warnings: z.array(nonblank),
  uncoveredStagingTableSteps: z.array(nonblank).length(4),
};
export const promotionDecisionSchema = z.discriminatedUnion("kind", [
  z.strictObject({ ...disclosures, kind: z.literal("allowed"), reasons: z.tuple([]) }),
  z.strictObject({ ...disclosures, kind: z.literal("refused"), reasons: z.array(nonblank).min(1) }),
]);
export type PromotionDecision = z.infer<typeof promotionDecisionSchema>;

export function sha512(bytes: Uint8Array | string): string {
  return createHash("sha512").update(bytes).digest("hex");
}
export function readJson<TData>(file: string, schema: z.ZodType<TData>): TData {
  return schema.parse(decodeAuthoredJson(readFileSync(file, "utf8")));
}
export function required(value: string | undefined, option: string): string {
  if (!value) throw new Error("Missing --" + option);
  return value;
}
export function runCli(action: () => number): void {
  try {
    process.exitCode = action();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 2;
  }
}
