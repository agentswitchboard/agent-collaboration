import { decodeAuthoredJson } from "../exact-json.ts";
import type { CheckRow, FeatureName, FeatureReport } from "../observations/features/report.ts";
import { touchesRouter } from "./journey-routing.ts";
import {
  programs,
  sha512,
  promotionDecisionSchema,
  featureReportSchema,
  switchboardPersonReportSchema,
  type ReleaseChangesReport,
  type PromotionDecision,
  type PromotionExceptionsFile,
  type ReportProvenance,
  type SwitchboardPersonReport,
  type StagingHost,
  type SwitchboardFeatureName,
} from "./release-schemas.ts";

export interface HostEvidence {
  readonly report: Buffer;
  readonly provenance: ReportProvenance;
  readonly switchboardReport: Buffer | undefined;
}
export interface PromotionInput {
  readonly changes: ReleaseChangesReport;
  readonly prodRouterSha: string;
  readonly candidateRouterSha: string;
  readonly candidateRouterVersion: string;
  readonly prodSwitchboardSha: string;
  readonly candidateSwitchboardSha: string;
  readonly cloudflare: HostEvidence;
  readonly selfHosted: Partial<HostEvidence>;
  readonly exceptions: PromotionExceptionsFile["exceptions"];
}
type Exception = PromotionInput["exceptions"][number];
type EvidenceRow = CheckRow | SwitchboardPersonReport["rows"][number];
interface Assessment {
  readonly input: PromotionInput;
  readonly reasons: string[];
  readonly warnings: string[];
  readonly current: Exception[];
}

function appliesToCandidate(exception: Exception, input: PromotionInput): boolean {
  if (exception.kind === "ownerWaiverDualHostParity")
    return (
      exception.commitSha === input.candidateRouterSha &&
      exception.switchboardCommitSha === input.candidateSwitchboardSha
    );
  const person = exception.feature === "person";
  if (exception.commitSha !== (person ? input.candidateSwitchboardSha : input.candidateRouterSha))
    return false;
  return (
    exception.kind !== "knownProductionFailure" ||
    exception.prodCommitSha === (person ? input.prodSwitchboardSha : input.prodRouterSha)
  );
}
function excuses(exception: Exception, row: EvidenceRow): boolean {
  switch (exception.kind) {
    case "ownerWaiverDualHostParity":
      return false;
    case "ownerWaiverProgram":
      return (
        row.feature === exception.feature &&
        (row.subject === exception.program ||
          (row.feature === "sessions" && row.subject.startsWith(exception.program + ", ")))
      );
    case "knownProductionFailure":
    case "ownerWaiverCheck":
      return (
        (exception.kind === "ownerWaiverCheck" || row.status === "failed") &&
        row.feature === exception.feature &&
        row.subject === exception.subject &&
        row.check === exception.check
      );
    default:
      return assertNever(exception);
  }
}
function assertNever(value: never): never {
  throw new Error("Unexpected exception " + String(value));
}
function checkRows(assessment: Assessment, host: StagingHost, rows: readonly EvidenceRow[]): void {
  for (const row of rows) {
    if (row.status !== "passed" && !assessment.current.some((exception) => excuses(exception, row)))
      assessment.reasons.push([host, row.status, row.feature, row.subject, row.check].join(": "));
  }
}

function checkRouterCoverage(assessment: Assessment, report: FeatureReport): void {
  const {
    input: { changes },
    reasons,
    current,
  } = assessment;
  const required = new Set<FeatureName>(changes.requiredRouterJourneys);
  if (
    changes.router.commits.length > 0 ||
    changes.router.hasProductChanges ||
    changes.requiredSwitchboardFeatures.includes("approvals") ||
    changes.switchboardTouchesRouterCoupledPaths ||
    changes.switchboard.changedPaths.some(touchesRouter)
  ) {
    for (const feature of ["tools", "sessions", "approvals", "upgrade"] as const)
      required.add(feature);
  }
  for (const feature of required) {
    if (!report.rows.some((row) => row.feature === feature))
      reasons.push("missingRouterJourney: " + feature);
  }
  for (const feature of ["tools", "sessions"] as const) {
    const subjects = report.rows.filter((row) => row.feature === feature).map((row) => row.subject);
    if (!required.has(feature) && !subjects.length) continue;
    for (const program of programs) {
      if (
        current.some(
          (entry) =>
            entry.kind === "ownerWaiverProgram" &&
            entry.program === program &&
            entry.feature === feature,
        )
      )
        continue;
      if (feature === "tools") {
        if (!subjects.includes(program)) reasons.push("missingProgram: tools " + program);
        continue;
      }
      const prefix = program + ", ";
      if (!subjects.includes(prefix + "this Mac"))
        reasons.push("missingProgram: sessions " + program + ", this Mac");
      if (
        !subjects.some((subject) => {
          const label = subject.slice(prefix.length).trim();
          return subject.startsWith(prefix) && label !== "" && label !== "this Mac";
        })
      )
        reasons.push("missingOtherMac: sessions " + program);
    }
  }
}
function checkProvenance(assessment: Assessment, host: StagingHost, proof: ReportProvenance): void {
  const { input, reasons, warnings } = assessment;
  if (proof.stagingHost !== host)
    reasons.push(
      host === "cloudflare" ? "missingCloudflareStagingProof" : "missingSelfHostedStagingParity",
    );
  const mismatch = (field: string): number => reasons.push(host + " provenance: " + field);
  if (proof.target !== "staging") mismatch("target");
  if (proof.routerDirty) mismatch("routerDirty");
  if (proof.switchboardDirty) mismatch("switchboardDirty");
  if (proof.expectedRouterBinarySha512 !== proof.runningHostBinarySha512)
    mismatch("runningHostBinarySha512");
  if (proof.routerCommit !== input.candidateRouterSha) mismatch("routerCommit");
  if (proof.routerVersion !== input.candidateRouterVersion) mismatch("routerVersion");
  if (proof.switchboardCommit !== input.candidateSwitchboardSha) mismatch("switchboardCommit");
  if (!proof.otherMacReceipt) warnings.push(host + " missing otherMacReceipt");
  if (!proof.workerDeployReceipt) warnings.push(host + " missing workerDeployReceipt");
}
function checkWebsite(
  assessment: Assessment,
  host: StagingHost,
  evidence: Partial<HostEvidence>,
): void {
  const { input, reasons } = assessment;
  const { changes } = input;
  const required = new Set<SwitchboardFeatureName>(changes.requiredSwitchboardFeatures);
  if (changes.switchboard.hasProductChanges) {
    required.add("sign-in");
    required.add("approvals");
  }
  const bytes = evidence.switchboardReport;
  const rows: SwitchboardPersonReport["rows"] = [];
  if (bytes) {
    const report = switchboardPersonReportSchema.parse(decodeAuthoredJson(bytes.toString("utf8")));
    if (sha512(bytes) !== evidence.provenance?.switchboardReportSha512)
      reasons.push(host + " switchboardReportSha512 mismatch");
    if (report.target !== "staging") reasons.push(host + " Switchboard target");
    if (report.switchboardCommit !== input.candidateSwitchboardSha)
      reasons.push(host + " Switchboard switchboardCommit");
    rows.push(...report.rows);
    checkRows(assessment, host, rows);
  } else if (required.size || evidence.provenance?.switchboardReportSha512) {
    reasons.push(host + " missingSwitchboardReport");
  }
  for (const feature of required) {
    if (!rows.some((row) => row.check === feature))
      reasons.push(host + " missingSwitchboardFeature: " + feature);
  }
}
function checkHost(
  assessment: Assessment,
  host: StagingHost,
  evidence: Partial<HostEvidence>,
): void {
  const { reasons, input } = assessment;
  const { report: bytes, provenance } = evidence;
  if (provenance) checkProvenance(assessment, host, provenance);
  if (bytes) {
    const report = featureReportSchema.parse(decodeAuthoredJson(bytes.toString("utf8")));
    if (sha512(bytes) !== provenance?.reportSha512) reasons.push(host + " reportSha512 mismatch");
    if (report.target !== "staging") reasons.push(host + " Router report target");
    if (report.routerVersion !== input.candidateRouterVersion)
      reasons.push(host + " report routerVersion");
    if (!report.rows.length) reasons.push(host + " emptyRouterReport");
    if (host === "cloudflare") checkRouterCoverage(assessment, report);
    else if (!report.rows.some((row) => row.feature === "approvals" && row.status === "passed"))
      reasons.push("missingSelfHostedApprovalsProof");
    checkRows(assessment, host, report.rows);
  }
  checkWebsite(assessment, host, evidence);
}

function checkDistinctHosts(assessment: Assessment, secondary: ReportProvenance): void {
  const { input, reasons } = assessment;
  const primary = input.cloudflare.provenance;
  if (new URL(secondary.targetOrigin).origin === new URL(primary.targetOrigin).origin)
    reasons.push("duplicateDualHostTargetOrigin");
  if (new URL(secondary.centralOrigin).origin === new URL(primary.centralOrigin).origin)
    reasons.push("duplicateDualHostCentralOrigin");
  if (secondary.reportSha512 === primary.reportSha512)
    reasons.push("duplicateDualHostReportSha512");
  if (
    secondary.switchboardReportSha512 !== undefined &&
    secondary.switchboardReportSha512 === primary.switchboardReportSha512
  )
    reasons.push("duplicateDualHostSwitchboardReportSha512");
}

export function evaluatePromotion(input: PromotionInput): PromotionDecision {
  const { changes, selfHosted } = input;
  const reasons: string[] = [];
  const warnings = [...changes.warnings];
  const current = input.exceptions.filter((entry) => appliesToCandidate(entry, input));
  for (const exception of input.exceptions)
    if (!current.includes(exception))
      warnings.push("staleUnusedException: " + exception.kind + " " + exception.commitSha);
  const assessment = { input, reasons, warnings, current };
  if (changes.router.sinceSha !== input.prodRouterSha) reasons.push("router.sinceSha");
  if (changes.router.untilSha !== input.candidateRouterSha) reasons.push("router.untilSha");
  if (changes.switchboard.sinceSha !== input.prodSwitchboardSha)
    reasons.push("switchboard.sinceSha");
  if (changes.switchboard.untilSha !== input.candidateSwitchboardSha)
    reasons.push("switchboard.untilSha");
  checkHost(assessment, "cloudflare", input.cloudflare);
  const supplied = Boolean(
    selfHosted.report || selfHosted.provenance || selfHosted.switchboardReport,
  );
  const waived = current.some((entry) => entry.kind === "ownerWaiverDualHostParity");
  if (
    (supplied || (changes.requiresDualHostStagingParity && !waived)) &&
    (!selfHosted.report || !selfHosted.provenance)
  )
    reasons.push("missingSelfHostedStagingParity");
  if (selfHosted.provenance) checkDistinctHosts(assessment, selfHosted.provenance);
  if (supplied) checkHost(assessment, "self-hosted-tokio-node", selfHosted);
  return promotionDecisionSchema.parse({
    kind: reasons.length ? "refused" : "allowed",
    reasons,
    warnings,
    uncoveredStagingTableSteps: [
      "1. A person opens a chat that joins and uses Router tools.",
      "2. The chat starts auto-mode helpers on this Mac and the other Mac.",
      "3. A helper starts its own helper and the next level is refused.",
      "7. A helper approval reaches the sleeping Lead and the answer takes effect.",
    ],
  });
}
