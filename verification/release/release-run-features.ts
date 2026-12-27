import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { parse } from "smol-toml";
import { z } from "zod";
import { featureNameSchema, reportPassed } from "../observations/features/report.ts";
import { targetSchema } from "../observations/features/target.ts";
import { runtimeClock, saveRecord } from "../observations/runtime/runtime-plan.ts";
import {
  checked,
  localInspector,
  runCommand,
  verifyCandidate,
  type BinaryInspector,
  type RunCommand,
} from "./candidate-binaries.ts";
import {
  commitSchema,
  featureReportSchema,
  nonblank,
  personRowSchema,
  readJson,
  reportProvenanceSchema,
  required,
  runCli,
  sha512,
  stagingHostSchema,
  switchboardFeatureNameSchema,
  switchboardPersonReportSchema,
  versionSchema,
  type SwitchboardFeatureName,
  type SwitchboardPersonReport,
} from "./release-schemas.ts";

interface Dependencies {
  readonly run: RunCommand;
  readonly inspector: BinaryInspector;
  readonly now: () => number;
}
const system: Dependencies = {
  run: runCommand,
  inspector: localInspector,
  now: runtimeClock.wallNow,
};
const manifest = z.object({
  workspace: z.object({ package: z.object({ version: versionSchema }) }),
});
function checkout(directory: string, run: RunCommand): { commit: string; dirty: boolean } {
  const git = (...args: string[]): string => checked("git", run(directory, "git", args)).trim();
  return {
    dirty: git("status", "--porcelain", "--untracked-files=all") !== "",
    commit: commitSchema.parse(git("rev-parse", "HEAD")),
  };
}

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
  return {
    routerDir,
    switchboardDir: resolve(required(values["switchboard-dir"], "switchboard-dir")),
    routerBinary: resolve(values["router-binary"] ?? join(routerDir, "target/debug/codex-router")),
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
type Options = ReturnType<typeof parseOptions>;
interface WebsiteRun {
  readonly options: Options;
  readonly run: RunCommand;
  readonly target: string;
  readonly switchboardCommit: string;
}
const recordedSchema = z.union([
  switchboardPersonReportSchema,
  z.strictObject({ rows: z.array(personRowSchema).min(1) }),
  z.array(personRowSchema).min(1),
]);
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
    const recorded = readJson(results, recordedSchema);
    if (
      "target" in recorded &&
      (recorded.target !== target || recorded.switchboardCommit !== switchboardCommit)
    )
      throw new Error("Recorded Switchboard target or commit differs");
    rows.push(...(Array.isArray(recorded) ? recorded : recorded.rows));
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
  const { routerDir, switchboardDir, evidence, targetFile, routerBinary } = options;
  const { run, inspector, now } = dependencies;
  const router = checkout(routerDir, run);
  const website = checkout(switchboardDir, run);
  if ((router.dirty || website.dirty) && !options.allowDirty)
    throw new Error("Dirty Router or Switchboard checkout");
  const routerVersion = manifest.parse(parse(readFileSync(join(routerDir, "Cargo.toml"), "utf8")))
    .workspace.package.version;
  const target = readJson(targetFile, targetSchema);
  if (
    ["report.json", "report.md", "report-provenance.json", "switchboard-report.json"].some((file) =>
      existsSync(join(evidence, file)),
    )
  )
    throw new Error("Use a fresh evidence folder");
  const hashes = verifyCandidate({ routerDir, routerBinary, target, run, inspector });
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
  if (result.status !== 0 && result.status !== 1)
    throw new Error("Router feature runner exited " + result.status);
  const bytes = readFileSync(join(evidence, "report.json"));
  const report = featureReportSchema.parse(JSON.parse(bytes.toString("utf8")));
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
  const routerDirty = router.dirty || routerAfter.dirty;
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
      "Cloudflare Workers staging-auth, staging-central-p1 and staging-app require version IDs and section 2 bundle evidence in workerDeployReceipt.",
    ],
  });
  saveRecord(join(evidence, "report-provenance.json"), provenance);
  return result.status === 0 && (!person || person.rows.every((row) => row.status === "passed"))
    ? 0
    : 1;
}
if (import.meta.main) runCli(() => runFeatures(process.argv.slice(2)));
