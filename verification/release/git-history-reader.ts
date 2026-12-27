import { execFileSync } from "node:child_process";
import { commitSchema, prMetadataSchema, type ChangedPrEntry } from "./release-schemas.ts";
import { lockBumpOnly, parsePrBody, workspaceBump } from "./journey-routing.ts";

export type ReadCommand = (cwd: string, command: string, args: readonly string[]) => string;
export const readCommand: ReadCommand = (cwd, command, args) =>
  execFileSync(command, args, {
    cwd,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });
interface HistoryOptions {
  readonly directory: string;
  readonly repository: "router" | "switchboard";
  readonly since: string;
  readonly until: string;
  readonly checkLatest: boolean;
  readonly noGh: boolean;
}
type GitRead = (...args: string[]) => string;
function versionPaths(git: GitRead, sha: string, paths: string[]): string[] {
  if (!paths.includes("Cargo.toml")) return [];
  const modified = git(
    "diff-tree",
    "--no-commit-id",
    "--name-only",
    "--diff-filter=M",
    sha + "^1",
    sha,
    "--",
    "Cargo.toml",
    "Cargo.lock",
  ).split("\n");
  if (!modified.includes("Cargo.toml")) return [];
  const versions = workspaceBump(
    git("show", sha + "^1:Cargo.toml"),
    git("show", sha + ":Cargo.toml"),
  );
  if (!versions) return [];
  const only = ["Cargo.toml"];
  if (
    modified.includes("Cargo.lock") &&
    lockBumpOnly(git("show", sha + "^1:Cargo.lock"), git("show", sha + ":Cargo.lock"), versions)
  )
    only.push("Cargo.lock");
  return only;
}
function githubRepo(git: GitRead): string {
  const origin = git("remote", "get-url", "origin").trim();
  const slug = /github\.com[/:]([\w.-]+\/[\w.-]+)$/u.exec(origin)?.[1];
  if (!slug) throw new Error("Cannot identify GitHub origin");
  return slug.replace(/\.git$/u, "");
}

export interface History {
  readonly sinceSha: string;
  readonly untilSha: string;
  readonly commits: ChangedPrEntry[];
  readonly changedPaths: string[];
  readonly warnings: string[];
}
export function readHistory(options: HistoryOptions, run: ReadCommand = readCommand): History {
  const { directory, repository } = options;
  const git: GitRead = (...args) => run(directory, "git", args);
  const resolve = (ref: string): string =>
    commitSchema.parse(git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}").trim());
  const sinceSha = resolve(options.since);
  const untilSha = resolve(options.until);
  if (options.checkLatest) {
    const latest = git("tag", "--list", "v*", "--sort=-version:refname").split("\n")[0];
    if (!latest || sinceSha !== resolve("refs/tags/" + latest))
      throw new Error(
        "--since must match latest v* tag (" +
          (latest || "none") +
          "), or use --allow-non-latest-prod-tag",
      );
  }
  const warnings: string[] = [];
  const commits: ChangedPrEntry[] = [];
  const log = git(
    "log",
    "--first-parent",
    "--format=%H %P%x09%s",
    sinceSha + ".." + untilSha,
    "--",
  );
  let cursor = untilSha;
  for (const line of log.split("\n").filter(Boolean)) {
    const tab = line.indexOf("\t");
    const [sha, parent] = line.slice(0, tab).split(" ");
    if (tab < 0 || sha !== cursor || !parent)
      throw new Error("Invalid first-parent range in " + repository);
    cursor = commitSchema.parse(parent);
    const subject = line.slice(tab + 1);
    const pr = /(?:\(#(\d+)\)$|^Merge pull request #(\d+)\b)/u.exec(subject);
    const number = pr ? Number(pr[1] ?? pr[2]) : null;
    let metadata = null;
    if (number !== null && !options.noGh) {
      try {
        const result = run(directory, "gh", [
          "pr",
          "view",
          String(number),
          "--repo",
          githubRepo(git),
          "--json",
          "number,title,body,mergeCommit",
        ]);
        const detail = prMetadataSchema.parse(JSON.parse(result));
        if (detail.number !== number || detail.mergeCommit?.oid !== sha)
          throw new Error("PR mismatch");
        metadata = detail;
      } catch {
        warnings.push(repository + " #" + number + " PR metadata unavailable or mismatched");
      }
    }
    const fields = parsePrBody(metadata?.body ?? "");
    if (!fields.ticket)
      warnings.push(
        "Missing Ticket / Deliverable: " + repository + " " + (number ? "#" + number : sha),
      );
    // Comparing two explicit trees avoids including a merge's diff against its second parent.
    const changedPaths = git(
      "diff-tree",
      "--no-commit-id",
      "--name-only",
      "-r",
      "-m",
      "--first-parent",
      "--no-renames",
      "-z",
      parent,
      sha,
      "--",
    )
      .split("\0")
      .filter(Boolean);
    const versionBumpOnly = repository === "router" ? versionPaths(git, sha, changedPaths) : [];
    commits.push({
      commitSha: sha,
      subject,
      number,
      metadata,
      ...fields,
      changedPaths,
      versionBumpOnly,
    });
  }
  if (cursor !== sinceSha)
    throw new Error("--since is not on the candidate first-parent history in " + repository);
  const changedPaths = [...new Set(commits.flatMap((entry) => entry.changedPaths))].sort();
  return { sinceSha, untilSha, commits, changedPaths, warnings };
}
