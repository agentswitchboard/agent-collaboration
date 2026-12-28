import { z } from "zod";

export const featureNameSchema = z.enum([
  "tools",
  "sessions",
  "approvals",
  "time",
  "board",
  "upgrade",
]);
export type FeatureName = z.infer<typeof featureNameSchema>;

/** `notRun` is for a check whose precondition failed. It never counts as a pass. */
export type CheckStatus = "passed" | "failed" | "notRun";

export interface CheckRow {
  readonly feature: FeatureName;
  readonly subject: string;
  readonly check: string;
  readonly status: CheckStatus;
  readonly observed: string;
}

export interface FeatureReport {
  readonly target: string;
  readonly routerVersion: string;
  readonly startedAt: string;
  readonly endedAt: string;
  readonly rows: readonly CheckRow[];
}

/** A run passes only when it checked something and every check passed. */
export function reportPassed(rows: readonly CheckRow[]): boolean {
  return rows.length > 0 && rows.every((row) => row.status === "passed");
}

/** One subject's checks in order: after the first failure the rest are reported, not skipped. */
export class CheckList {
  readonly rows: CheckRow[] = [];
  readonly #feature: FeatureName;
  readonly #subject: string;

  constructor(feature: FeatureName, subject: string) {
    this.#feature = feature;
    this.#subject = subject;
  }

  add(check: string, status: CheckStatus, observed: string): void {
    this.rows.push({
      feature: this.#feature,
      subject: this.#subject,
      check,
      status,
      observed: observed.replaceAll(/\s+/gu, " ").trim().slice(0, 400),
    });
  }

  /** Runs one check. The returned value is absent when the check failed. */
  async run<T>(
    check: string,
    body: () => Promise<{ readonly value: T; readonly observed: string }>,
  ): Promise<T | undefined> {
    try {
      const { value, observed } = await body();
      this.add(check, "passed", observed);
      return value;
    } catch (error) {
      this.add(check, "failed", error instanceof Error ? error.message : String(error));
      return undefined;
    }
  }

  notRun(checks: readonly string[], because: string): void {
    for (const check of checks) this.add(check, "notRun", because);
  }
}

export function renderReport(report: FeatureReport): string {
  const counts = { passed: 0, failed: 0, notRun: 0 };
  for (const row of report.rows) counts[row.status] += 1;
  const cell = (text: string): string => text.replaceAll("|", "\\|");
  return [
    `# Feature check: ${report.target}, ${report.routerVersion}`,
    "",
    `${report.startedAt} to ${report.endedAt}. ${counts.passed} passed, ${counts.failed} failed, ${counts.notRun} not run.`,
    "",
    "| Feature | Who | Check | Result | Seen |",
    "| --- | --- | --- | --- | --- |",
    ...report.rows.map(
      (row) =>
        `| ${row.feature} | ${cell(row.subject)} | ${cell(row.check)} | ${row.status === "notRun" ? "not run" : row.status} | ${cell(row.observed)} |`,
    ),
    "",
  ].join("\n");
}
