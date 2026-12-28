import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { decodeAuthoredJson } from "../exact-json.ts";
import { z } from "zod";
import { featureNameSchema, reportPassed } from "../observations/features/report.ts";
import { targetSchema } from "../observations/features/target.ts";
import { runtimeClock, saveRecord } from "../observations/runtime/runtime-plan.ts";
import type { GraphGate } from "../tooling/assert-tls-provider-graph.ts";
import {
  checkout,
  localInspector,
  runCommand,
  prepareCandidateBuild,
  verifyPreparedCandidate,
  workspaceVersion,
  type BinaryInspector,
  type RunCommand,
} from "./candidate-binaries.ts";
import {
  buildReceiptSchema,
  featureReportSchema,
  nonblank,
  readJson,
  reportProvenanceSchema,
  required,
  runCli,
  sha512,
  stagingHostSchema,
  switchboardFeatureNameSchema,
  switchboardPersonReportSchema,
  type SwitchboardFeatureName,
  type SwitchboardPersonReport,
} from "./release-schemas.ts";

interface Dependencies {
  readonly run: RunCommand;
  readonly inspector: BinaryInspector;
  readonly now: () => number;
  readonly gate?: GraphGate;
}
const system: Dependencies = {
  run: runCommand,
  inspector: localInspector,
  now: runtimeClock.wallNow,
};
interface FeatureCommand {
  readonly feature: SwitchboardFeatureName;
  readonly command: string;
}
function parseCommand(entry: string): FeatureCommand {
  const index = entry.indexOf("=");
  if (index < 1) throw new Error("Expected feature=command");
  return {
    feature: switchboardFeatureNameSchema.parse(entry.slice(0, index)),
    command: nonblank.parse(entry.slice(index + 1)),
  };
}
function parseOptions(args: string[]) {
  const string = { type: "string" } as const;
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: {
      "prepare-build": string,
      "build-receipt": string,
      target: string,
      evidence: string,
      "router-dir": string,
      "switchboard-dir": string,
      "target-origin": string,
      "central-origin": string,
      "staging-host": string,
      "router-binary": string,
      before: string,
      "switchboard-feature-cmd": { ...string, multiple: true },
      "switchboard-results": string,
      "other-mac-receipt": string,
      "worker-deploy-receipt": string,
      "allow-dirty": { type: "boolean" },
    },
  });
  const routerDir = resolve(required(values["router-dir"], "router-dir"));
  if (values["prepare-build"] !== undefined) {
    const allowed = ["prepare-build", "router-dir", "router-binary", "allow-dirty"];
    if (positionals.length || Object.keys(values).some((key) => !allowed.includes(key)))
      throw new Error("--prepare-build does not accept feature run options");
    return {
      kind: "prepare" as const,
      routerDir,
      receiptFile: resolve(required(values["prepare-build"], "prepare-build")),
      routerBinary: resolve(
        values["router-binary"] ?? join(routerDir, "target/debug/codex-router"),
      ),
      allowDirty: values["allow-dirty"] === true,
    };
  }
  if (values["router-binary"] !== undefined)
    throw new Error("--router-binary requires --prepare-build");
  return {
    kind: "run" as const,
    receiptFile: resolve(required(values["build-receipt"], "build-receipt")),
    routerDir,
    switchboardDir: resolve(required(values["switchboard-dir"], "switchboard-dir")),
    targetFile: resolve(required(values.target, "target")),
    evidence: resolve(required(values.evidence, "evidence")),
    targetOrigin: z.url().parse(values["target-origin"]),
    centralOrigin: z.url().parse(values["central-origin"]),
    stagingHost: stagingHostSchema.parse(values["staging-host"]),
    before: values.before ? resolve(values.before) : undefined,
    allowDirty: values["allow-dirty"] === true,
    features: z.array(featureNameSchema).min(1).parse(positionals),
    commands: (values["switchboard-feature-cmd"] ?? []).map(parseCommand),
    results: values["switchboard-results"],
    otherMacReceipt: values["other-mac-receipt"],
    workerDeployReceipt: values["worker-deploy-receipt"],
  };
}
type Options = Extract<ReturnType<typeof parseOptions>, { kind: "run" }>;
interface WebsiteRun {
  readonly options: Options;
  readonly run: RunCommand;
  readonly target: string;
  readonly switchboardCommit: string;
}
function collectWebsite({
  options,
  run,
  target,
  switchboardCommit,
}: WebsiteRun): SwitchboardPersonReport | undefined {
  const { commands, results, evidence, switchboardDir } = options;
  if (!commands.length && results === undefined) return undefined;
  const rows: SwitchboardPersonReport["rows"] = [];
  if (results !== undefined) {
    const recorded = readJson(results, switchboardPersonReportSchema);
    if (recorded.target !== target || recorded.switchboardCommit !== switchboardCommit)
      throw new Error("Recorded Switchboard target or commit differs");
    rows.push(...recorded.rows);
  }
  const seen = new Set<string>();
  for (const [index, { feature, command }] of commands.entries()) {
    const suffix = seen.has(feature) ? "-" + (index + 1) : "";
    seen.add(feature);
    const file = join(evidence, "switchboard-" + feature + suffix + ".log");
    // Only the operator's explicit command is shell input. Nothing from Git or PRs is interpolated.
    const result = run(switchboardDir, "/bin/sh", ["-c", command]);
    writeFileSync(file, result.stdout + "\n" + result.stderr, { flag: "wx", mode: 0o600 });
    rows.push({
      feature: "person",
      subject: "switchboard",
      check: feature,
      status: result.status === 0 ? "passed" : "failed",
      observed: file + " exit " + result.status,
    });
  }
  const report = switchboardPersonReportSchema.parse({ target, switchboardCommit, rows });
  saveRecord(join(evidence, "switchboard-report.json"), report);
  return report;
}

export function runFeatures(args: string[], dependencies: Dependencies = system): number {
  const options = parseOptions(args);
  if (options.kind === "prepare") {
    if (existsSync(options.receiptFile)) throw new Error("Build receipt already exists");
    const receipt = prepareCandidateBuild({ ...options, ...dependencies });
    saveRecord(options.receiptFile, receipt);
    return 0;
  }
  return runPreparedFeatures(options, dependencies);
}
function runPreparedFeatures(options: Options, dependencies: Dependencies): number {
  const { routerDir, switchboardDir, evidence, targetFile, receiptFile } = options;
  const buildReceipt = readJson(receiptFile, buildReceiptSchema);
  const { run, inspector, now } = dependencies;
  const router = checkout(routerDir, run);
  const website = checkout(switchboardDir, run);
  if ((router.dirty || website.dirty) && !options.allowDirty)
    throw new Error("Dirty Router or Switchboard checkout");
  const routerVersion = workspaceVersion(routerDir);
  const target = readJson(targetFile, targetSchema);
  if (
    ["report.json", "report.md", "report-provenance.json", "switchboard-report.json"].some((file) =>
      existsSync(join(evidence, file)),
    )
  )
    throw new Error("Use a fresh evidence folder");
  const hashes = verifyPreparedCandidate({
    routerDir,
    routerCommit: router.commit,
    routerVersion,
    buildReceipt,
    target,
    run,
    inspector,
    allowDirty: options.allowDirty,
  });
  mkdirSync(evidence, { recursive: true, mode: 0o700 });
  const result = run(routerDir, process.execPath, [
    "verification/observations/features/run.ts",
    ...options.features,
    "--target",
    targetFile,
    "--evidence",
    evidence,
    ...(options.before ? ["--before", options.before] : []),
  ]);
  const reportPath = join(evidence, "report.json");
  if (result.status !== 0 && (result.status !== 1 || !existsSync(reportPath))) {
    throw new Error(
      ["Router feature runner exited " + result.status, result.stderr.trim(), result.stdout.trim()]
        .filter(Boolean)
        .join("\n"),
    );
  }
  const bytes = readFileSync(reportPath);
  const report = featureReportSchema.parse(decodeAuthoredJson(bytes.toString("utf8")));
  if (
    report.target !== target.name ||
    report.routerVersion !== routerVersion ||
    reportPassed(report.rows) !== (result.status === 0)
  )
    throw new Error("Router report disagrees with target, build or exit code");
  const person = collectWebsite({
    options,
    run,
    target: target.name,
    switchboardCommit: website.commit,
  });
  const routerAfter = checkout(routerDir, run);
  const websiteAfter = checkout(switchboardDir, run);
  if (routerAfter.commit !== router.commit || websiteAfter.commit !== website.commit)
    throw new Error("Candidate changed during checks");
  const routerDirty = buildReceipt.routerDirty || router.dirty || routerAfter.dirty;
  const switchboardDirty = website.dirty || websiteAfter.dirty;
  if ((routerDirty || switchboardDirty) && !options.allowDirty)
    throw new Error("Dirty checkout after checks");
  const provenance = reportProvenanceSchema.parse({
    schemaVersion: 1,
    target: target.name,
    stagingHost: options.stagingHost,
    targetOrigin: options.targetOrigin,
    centralOrigin: options.centralOrigin,
    routerCommit: router.commit,
    routerDirty,
    routerVersion,
    ...hashes,
    switchboardCommit: website.commit,
    switchboardDirty,
    reportSha512: sha512(bytes),
    ...(person
      ? { switchboardReportSha512: sha512(readFileSync(join(evidence, "switchboard-report.json"))) }
      : {}),
    recordedAt: new Date(now()).toISOString(),
    ...(options.otherMacReceipt !== undefined ? { otherMacReceipt: options.otherMacReceipt } : {}),
    ...(options.workerDeployReceipt !== undefined
      ? { workerDeployReceipt: options.workerDeployReceipt }
      : {}),
    externalVerificationLimits: [
      "The otherMac binary requires the SHA-512 build record in otherMacReceipt.",
      "Deployed Cloudflare staging Workers require version IDs and section 2 bundle evidence in workerDeployReceipt.",
      "The --target-origin and --central-origin values are operator-supplied and are not queried back from the Host's live Central enrollment.",
    ],
  });
  saveRecord(join(evidence, "report-provenance.json"), provenance);
  return result.status === 0 && (!person || person.rows.every((row) => row.status === "passed"))
    ? 0
    : 1;
}
if (import.meta.main) runCli(() => runFeatures(process.argv.slice(2)));
