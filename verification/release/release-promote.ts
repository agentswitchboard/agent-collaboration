import { readFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { evaluatePromotion, type HostEvidence } from "./promotion-gate.ts";
import {
  commitSchema,
  promotionExceptionsFileSchema,
  readJson,
  releaseChangesReportSchema,
  reportProvenanceSchema,
  required,
  runCli,
  versionSchema,
  type PromotionDecision,
} from "./release-schemas.ts";

function markdown(decision: PromotionDecision): string {
  const section = (title: string, items: string[]): string =>
    ["## " + title, ...items.map((item) => "- " + item)].join("\n");
  return [
    "# Promotion " + decision.kind,
    section("Refusals", decision.reasons),
    section("Warnings", decision.warnings),
    section("Manual staging steps", decision.uncoveredStagingTableSteps),
  ].join("\n\n");
}
export function promote(args: string[]): number {
  const path = { type: "string" } as const;
  const { values } = parseArgs({
    args,
    options: {
      changes: path,
      "prod-router-sha": path,
      "candidate-router-sha": path,
      "candidate-router-version": path,
      "prod-switchboard-sha": path,
      "candidate-switchboard-sha": path,
      report: path,
      provenance: path,
      "switchboard-report": path,
      "self-hosted-report": path,
      "self-hosted-provenance": path,
      "self-hosted-switchboard-report": path,
      exceptions: path,
      "check-only": { type: "boolean" },
      json: { type: "boolean" },
    },
  });
  if (!values["check-only"]) throw new Error("--check-only is required");
  const selfHosted: Partial<HostEvidence> = {
    ...(values["self-hosted-report"] !== undefined
      ? { report: readFileSync(values["self-hosted-report"]) }
      : {}),
    ...(values["self-hosted-provenance"] !== undefined
      ? { provenance: readJson(values["self-hosted-provenance"], reportProvenanceSchema) }
      : {}),
    switchboardReport:
      values["self-hosted-switchboard-report"] === undefined
        ? undefined
        : readFileSync(values["self-hosted-switchboard-report"]),
  };
  const decision = evaluatePromotion({
    changes: readJson(required(values.changes, "changes"), releaseChangesReportSchema),
    prodRouterSha: commitSchema.parse(values["prod-router-sha"]),
    candidateRouterSha: commitSchema.parse(values["candidate-router-sha"]),
    candidateRouterVersion: versionSchema.parse(values["candidate-router-version"]),
    prodSwitchboardSha: commitSchema.parse(values["prod-switchboard-sha"]),
    candidateSwitchboardSha: commitSchema.parse(values["candidate-switchboard-sha"]),
    cloudflare: {
      report: readFileSync(required(values.report, "report")),
      provenance: readJson(required(values.provenance, "provenance"), reportProvenanceSchema),
      switchboardReport:
        values["switchboard-report"] === undefined
          ? undefined
          : readFileSync(values["switchboard-report"]),
    },
    selfHosted,
    exceptions:
      values.exceptions === undefined
        ? []
        : readJson(values.exceptions, promotionExceptionsFileSchema).exceptions,
  });
  console.log(values.json ? JSON.stringify(decision, null, 2) : markdown(decision));
  return decision.kind === "allowed" ? 0 : 1;
}
if (import.meta.main) runCli(() => promote(process.argv.slice(2)));
