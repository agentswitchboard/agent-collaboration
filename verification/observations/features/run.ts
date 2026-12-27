import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import { checkApprovals } from "./approvals.ts";
import { checkBoard } from "./board.ts";
import {
  CheckList,
  featureNameSchema,
  renderReport,
  reportPassed,
  type CheckRow,
  type FeatureName,
} from "./report.ts";
import { RouterCli, type Caller } from "./router-cli.ts";
import { checkSessions } from "./sessions.ts";
import { targetSchema } from "./target.ts";
import { checkTime } from "./time.ts";
import { checkTools } from "./tools.ts";
import { checkUpgrade, saveInventory } from "./upgrade.ts";

const USAGE = [
  "usage: node verification/observations/features/run.ts FEATURE... --target TARGET.json --evidence DIR",
  "       node verification/observations/features/run.ts --save-inventory FILE --target TARGET.json",
  "",
  `FEATURE: ${featureNameSchema.options.join(", ")}. "upgrade" also needs --before FILE.`,
  "",
  "Run it from an admitted chat, such as Claude Code: that chat starts the sessions, gets",
  "their messages and answers their requests. It starts real sessions on cheap models and",
  "closes them. Exit code 0 means that every check passed; a check that did not run is not",
  "a pass. The skill verify-codex-router says when to run which feature.",
].join("\n");

interface RunOptions {
  readonly before: string | undefined;
}

function checkFeature(
  feature: FeatureName,
  cli: RouterCli,
  caller: Caller,
  options: RunOptions,
): Promise<readonly CheckRow[]> {
  switch (feature) {
    case "tools":
      return checkTools(cli, caller);
    case "sessions":
      return checkSessions(cli, caller);
    case "approvals":
      return checkApprovals(cli);
    case "time":
      return checkTime(cli, caller);
    case "board":
      return checkBoard(cli);
    case "upgrade":
      return checkUpgrade(cli, options.before);
  }
}

async function runFeatures(
  features: readonly FeatureName[],
  cli: RouterCli,
  evidence: string,
  options: RunOptions,
): Promise<boolean> {
  const startedAt = new Date(runtimeClock.wallNow()).toISOString();
  const caller = await cli.caller();
  const rows: CheckRow[] = [];
  // One feature after the other: together they would start a dozen programs at once.
  for (const feature of features) {
    try {
      rows.push(...(await checkFeature(feature, cli, caller, options)));
    } catch (error) {
      // What the other features showed must still be reported.
      const list = new CheckList(feature, "the check itself");
      list.add(
        "it runs to its end",
        "failed",
        error instanceof Error ? error.message : String(error),
      );
      rows.push(...list.rows);
    }
  }
  const report = {
    target: cli.target.name,
    routerVersion: caller.routerVersion,
    startedAt,
    endedAt: new Date(runtimeClock.wallNow()).toISOString(),
    rows,
  };
  mkdirSync(evidence, { recursive: true, mode: 0o700 });
  writeFileSync(join(evidence, "report.json"), `${JSON.stringify(report, null, 2)}\n`, {
    mode: 0o600,
  });
  const text = renderReport(report);
  writeFileSync(join(evidence, "report.md"), text, { mode: 0o600 });
  process.stdout.write(text);
  return reportPassed(rows);
}

async function main(): Promise<void> {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: {
      target: { type: "string" },
      evidence: { type: "string" },
      before: { type: "string" },
      "save-inventory": { type: "string" },
      help: { type: "boolean", short: "h" },
    },
  });
  const inventory = values["save-inventory"];
  if (values.help === true || (positionals.length === 0 && inventory === undefined)) {
    process.stdout.write(`${USAGE}\n`);
    return;
  }
  if (values.target === undefined) throw new Error(`--target is missing\n${USAGE}`);
  const target = targetSchema.parse(JSON.parse(readFileSync(values.target, "utf8")));
  const cli = new RouterCli(target);
  if (inventory !== undefined) {
    const { kinds } = await saveInventory(cli, resolve(inventory));
    for (const [name, ids] of Object.entries(kinds)) {
      process.stdout.write(`${name}: ${ids.length}\n`);
    }
    return;
  }
  if (values.evidence === undefined) throw new Error(`--evidence is missing\n${USAGE}`);
  const features = positionals.map((name) => featureNameSchema.parse(name));
  const passed = await runFeatures(features, cli, resolve(values.evidence), {
    before: values.before,
  });
  if (!passed) process.exitCode = 1;
}

await main();
