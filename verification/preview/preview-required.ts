import { checked, runCommand, type RunCommand } from "../release/candidate-binaries.ts";
import type { Checkouts, PreviewReport } from "./preview-schemas.ts";

export function changedFilesInCheckout(directory: string, run: RunCommand = runCommand): string[] {
  const git = (...args: string[]) => run(directory, "git", args);
  let base = git("merge-base", "HEAD", "origin/main");
  if (base.status !== 0) {
    const main = git("rev-parse", "--verify", "--quiet", "origin/main");
    if (main.status !== 1) checked("git merge-base", base);
    base = git("rev-parse", "HEAD~1");
    if (base.status !== 0 && checked("git", git("rev-list", "--count", "HEAD")).trim() === "1")
      return [];
  }
  const paths = (revision: string) =>
    checked("git diff", git("diff", "--name-only", "-z", revision))
      .split("\0")
      .filter(Boolean);
  return [...new Set([...paths(checked("git", base).trim() + "...HEAD"), ...paths("HEAD")])].sort();
}

export function requiredChecksForChanges(input: {
  readonly router: readonly string[];
  readonly website: readonly string[];
  readonly tui: readonly string[];
  readonly tuiIncluded: boolean;
}): readonly string[] {
  const required = ["two-mac-linked", "board-post-without-join", "website-loopback-smoke"];
  const touches = (...roots: string[]) =>
    input.router.some((path) => roots.some((root) => path.startsWith(root + "/")));
  const shared = touches(
    "crates/codex-router-host",
    "crates/collaboration-mcp",
    "crates/collaboration-service",
    "crates/collaboration-runtime",
  );
  if (shared || touches("crates/acp-client-runtime", "providers"))
    required.push("claude-live-prompt", "antigravity-live-prompt");
  const codex = touches(
    "crates/codex-native-integration",
    "crates/codex-account-adapter",
    "crates/codex-router-proxy",
  );
  if (shared || codex) required.push("codex-live-prompt");
  // Omitting the app from the run cannot waive coverage required by the diff.
  if (
    input.tui.length > 0 ||
    input.router.some((path) => path.startsWith("verification/preview/preview-tui"))
  ) {
    const requireCodexChat = codex || input.tui.some((path) => /codex/iu.test(path));
    for (let step = 1; step <= 9; step++) {
      if (step !== 4 || requireCodexChat) required.push("app " + step);
    }
  } else if (codex && input.tuiIncluded) required.push("app 4");
  return required;
}

export function requiredChecksForCheckouts({ router, website, tui }: Checkouts): readonly string[] {
  return requiredChecksForChanges({
    router: changedFilesInCheckout(router.directory),
    website: changedFilesInCheckout(website.directory),
    tui:
      tui && tui.note !== "prebuilt signed binaries from manifest"
        ? changedFilesInCheckout(tui.directory)
        : [],
    tuiIncluded: tui !== undefined,
  });
}

type Results = Pick<PreviewReport, "rows" | "walk">;

export function missingRequiredChecks(report: Results, requiredIds: readonly string[]): string[] {
  const missing: string[] = [];
  for (const id of requiredIds) {
    const step = report.walk.find((row) => `app ${row.step}` === id);
    const result = step ?? report.rows.find((row) => row.check === id);
    if (!result || result.status === "notRun") missing.push(step ? id + ": " + step.title : id);
  }
  return missing;
}

export function notTestedSummary(
  report: Results & Partial<Pick<PreviewReport, "missingRequired">>,
): string {
  const names = [
    ...report.rows.filter((row) => row.status === "notRun").map((row) => row.check),
    ...report.walk
      .filter((row) => row.status === "notRun")
      .map((row) => `app ${row.step} (${row.title})`),
  ];
  for (const id of report.missingRequired ?? []) {
    if (
      !report.rows.some((row) => row.check === id) &&
      !report.walk.some((row) => id.startsWith(`app ${row.step}:`))
    )
      names.push(id);
  }
  return names.length === 0
    ? "Not tested: nothing — every check in this preview ran."
    : `Not tested (${names.length}): ${names.join(", ").replaceAll(/\s+/gu, " ")}.`;
}
