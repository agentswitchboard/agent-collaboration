import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { readHistory, type History, type ReadCommand } from "./git-history-reader.ts";
import { routerRoute, switchboardRoute, touchesRouter } from "./journey-routing.ts";
import {
  required,
  releaseChangesReportSchema,
  runCli,
  type ReleaseChangesReport,
} from "./release-schemas.ts";

export function classifyChanges(router: History, switchboard: History): ReleaseChangesReport {
  const routerRoutes = router.commits.flatMap((entry) =>
    entry.changedPaths.map((path) => routerRoute(path, entry.versionBumpOnly.includes(path))),
  );
  const websiteRoutes = switchboard.changedPaths.map(switchboardRoute);
  const { warnings: routerWarnings, ...routerRange } = router;
  const { warnings: websiteWarnings, ...websiteRange } = switchboard;
  return releaseChangesReportSchema.parse({
    schemaVersion: 1,
    router: {
      ...routerRange,
      hasProductChanges: routerRoutes.some((route) => route.features.length > 0),
    },
    switchboard: {
      ...websiteRange,
      hasProductChanges: websiteRoutes.some((route) => route.features.length > 0),
    },
    requiredRouterJourneys: [...new Set(routerRoutes.flatMap((route) => route.features))],
    requiredSwitchboardFeatures: [...new Set(websiteRoutes.flatMap((route) => route.features))],
    switchboardTouchesRouterCoupledPaths: switchboard.changedPaths.some(touchesRouter),
    requiresDualHostStagingParity: [...routerRoutes, ...websiteRoutes].some(
      (route) => route.parity,
    ),
    warnings: [...routerWarnings, ...websiteWarnings],
  });
}

export function inventory(
  args: string[],
  run?: ReadCommand,
): { report: ReleaseChangesReport; json: boolean; exit: number } {
  const string = { type: "string" } as const;
  const flag = { type: "boolean" } as const;
  const { values } = parseArgs({
    args,
    options: {
      since: string,
      until: string,
      "router-dir": string,
      "switchboard-dir": string,
      "switchboard-since": string,
      "switchboard-until": string,
      "switchboard-unchanged-at": string,
      "allow-non-latest-prod-tag": flag,
      "no-gh": flag,
      "require-links": flag,
      json: flag,
    },
  });
  const unchanged = values["switchboard-unchanged-at"];
  if (
    unchanged !== undefined &&
    (values["switchboard-since"] !== undefined || values["switchboard-until"] !== undefined)
  )
    throw new Error("Choose a Switchboard range or --switchboard-unchanged-at");
  const since = required(
    unchanged ?? values["switchboard-since"],
    "switchboard-since or --switchboard-unchanged-at",
  );
  const noGh = values["no-gh"] === true;
  const router = readHistory(
    {
      directory: resolve(values["router-dir"] ?? resolve(import.meta.dirname, "../..")),
      repository: "router",
      since: required(values.since, "since"),
      until: values.until ?? "HEAD",
      checkLatest: !values["allow-non-latest-prod-tag"],
      noGh,
    },
    run,
  );
  const website = readHistory(
    {
      directory: resolve(required(values["switchboard-dir"], "switchboard-dir")),
      repository: "switchboard",
      since,
      until: unchanged ?? values["switchboard-until"] ?? "HEAD",
      checkLatest: false,
      noGh,
    },
    run,
  );
  const report = classifyChanges(router, website);
  const missing = [...router.commits, ...website.commits].some((entry) => !entry.ticket);
  return { report, json: values.json === true, exit: values["require-links"] && missing ? 1 : 0 };
}
function renderInventory(report: ReleaseChangesReport): string {
  const lines = ["# Release changes"];
  for (const name of ["router", "switchboard"] as const) {
    const range = report[name];
    lines.push("## " + name + " " + range.sinceSha + ".." + range.untilSha);
    for (const entry of range.commits)
      lines.push(
        "- " + entry.commitSha + " " + entry.subject + " " + (entry.ticket ?? ""),
        ...entry.changedPaths.map((path) => "  - " + path),
      );
  }
  lines.push(
    "Router journeys: " + report.requiredRouterJourneys.join(", "),
    "Switchboard features: " + report.requiredSwitchboardFeatures.join(", "),
    "Dual-host parity: " + report.requiresDualHostStagingParity,
    "Router coupling: " + report.switchboardTouchesRouterCoupledPaths,
    ...report.warnings,
  );
  return lines.join("\n");
}
if (import.meta.main)
  runCli(() => {
    const { report, json, exit } = inventory(process.argv.slice(2));
    console.log(json ? JSON.stringify(report, null, 2) : renderInventory(report));
    return exit;
  });
