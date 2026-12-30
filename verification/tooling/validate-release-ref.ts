// release.yml runs this from the dispatch checkout without installing packages.
import { spawnSync } from "node:child_process";
import { parseArgs } from "node:util";

export class ReleaseRefError extends Error {}
export type GitRunner = (
  args: readonly string[],
  cwd: string,
) => {
  status: number | null;
  stdout: string;
  stderr: string;
};

type Semver = readonly [number, number, number];
const strictSemver = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/u;

export function parseStrictSemver(version: string): Semver {
  const match = strictSemver.exec(version);
  if (!match)
    throw new ReleaseRefError(`Expected strict major.minor.patch version, received ${version}`);
  const parts: Semver = [Number(match[1]), Number(match[2]), Number(match[3])];
  if (!parts.every(Number.isSafeInteger))
    throw new ReleaseRefError(`Unsafe version component in ${version}`);
  return parts;
}

export function compareSemver(a: Semver, b: Semver): -1 | 0 | 1 {
  for (const index of [0, 1, 2] as const) {
    if (a[index] !== b[index]) return a[index] < b[index] ? -1 : 1;
  }
  return 0;
}

interface ReleaseTag {
  readonly tag: string;
  readonly version: Semver;
}

export function highestReleaseTag(tags: string, exclude?: string): ReleaseTag | undefined {
  let highest: ReleaseTag | undefined;
  for (const tag of tags.split("\n")) {
    if (tag === exclude || !tag.startsWith("v") || !strictSemver.test(tag.slice(1))) continue;
    const version = parseStrictSemver(tag.slice(1));
    if (!highest || compareSemver(version, highest.version) > 0) highest = { tag, version };
  }
  return highest;
}

export function isForbiddenHotfixPath(path: string): string | undefined {
  if (/(?:^|\/)(?:legacy-)?migrations\//u.test(path)) return "database migration";
  if (/(?:^|\/)(?:object|workspace|account|sync)_migrations\.rs$/u.test(path))
    return "migration source";
  if (/(?:^|\/)schema\.sql$/u.test(path)) return "database schema";
  if (
    /(?:^|\/)(?:wrangler[^/]*\.(?:toml|json|jsonc|ts|js|mjs)|cloudflare[^/]*\.config\.[^/]+)$/u.test(
      path,
    )
  )
    return "Wrangler or Cloudflare binding configuration";
  if (/^(?:\.github|verification\/(?:tooling|release)|scripts\/tooling)\//u.test(path))
    return "CI or release automation";
  return undefined;
}

type ReleaseKind = "normal" | "hotfix";
export function parseReleaseKind(value: string): ReleaseKind {
  if (value === "normal" || value === "hotfix") return value;
  throw new ReleaseRefError("release_kind must be normal or hotfix");
}

interface ReleaseRefOptions {
  repositoryRoot: string;
  tag: string;
  releaseKind: ReleaseKind;
  baseTag?: string;
  dryRun?: boolean;
  githubRef?: string;
  fetchOrigin?: boolean;
  requireHeadMatch?: boolean;
}

type ReleaseRef = { version: string; sourceCommit: string } & (
  | { releaseKind: "normal"; baseTag?: never; baseCommit?: never }
  | { releaseKind: "hotfix"; baseTag: string; baseCommit: string }
);

function tagVersion(tag: string, label: string): Semver {
  if (!tag.startsWith("v")) throw new ReleaseRefError(`${label} must be v<major>.<minor>.<patch>`);
  return parseStrictSemver(tag.slice(1));
}

const runGit: GitRunner = (args, cwd) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8" });
  if (result.error) throw new ReleaseRefError(result.error.message);
  return result;
};

export function verifyReleaseRef(
  options: ReleaseRefOptions,
  runner: GitRunner = runGit,
): ReleaseRef {
  const { tag, baseTag = "", githubRef, dryRun } = options;
  const releaseKind = parseReleaseKind(options.releaseKind);
  if (releaseKind === "normal" && baseTag)
    throw new ReleaseRefError("base_tag is only valid when release_kind=hotfix");
  if (!dryRun && githubRef !== undefined && githubRef !== "refs/heads/main")
    throw new ReleaseRefError("Publish releases from main using --ref main");

  function git(...args: string[]): string {
    const result = runner(args, options.repositoryRoot);
    if (result.status !== 0)
      throw new ReleaseRefError(`git ${args.join(" ")} failed: ${result.stderr.trim()}`);
    return result.stdout;
  }
  function resolveCommit(ref: string): string {
    const commit = git("rev-parse", ref).trim();
    if (!commit) throw new ReleaseRefError(`Missing commit for ${ref}`);
    return commit;
  }
  function requireAncestor(ancestor: string, descendant: string, message: string): void {
    const result = runner(
      ["merge-base", "--is-ancestor", ancestor, descendant],
      options.repositoryRoot,
    );
    if (result.status !== 0) throw new ReleaseRefError(`${message} ${result.stderr}`.trim());
  }

  if (options.fetchOrigin) git("fetch", "--quiet", "--tags", "origin", "main");
  if (releaseKind === "normal" && dryRun && tag.trim() === "") {
    return { releaseKind, version: "", sourceCommit: resolveCommit("HEAD") };
  }
  const candidate = tagVersion(tag, "tag");
  const version = tag.slice(1);
  function checkedSource(): string {
    const source = resolveCommit(`refs/tags/${tag}^{commit}`);
    if (options.requireHeadMatch) {
      if (resolveCommit("HEAD") !== source)
        throw new ReleaseRefError("Checked-out HEAD does not match the release tag");
      if (git("tag", "--points-at", "HEAD", "--list", tag).trim() !== tag)
        throw new ReleaseRefError("Release tag is not exact for HEAD");
    }
    return source;
  }
  if (releaseKind === "normal") {
    const sourceCommit = checkedSource();
    requireAncestor(sourceCommit, "origin/main", `${tag} (${sourceCommit}) is not on origin/main`);
    return { releaseKind, version, sourceCommit };
  }
  if (compareSemver(candidate, tagVersion(baseTag, "base_tag")) <= 0)
    throw new ReleaseRefError(`${tag} must be strictly newer than ${baseTag}`);
  const highest = highestReleaseTag(git("tag", "--list", "v*"), tag);
  if (highest && compareSemver(candidate, highest.version) <= 0)
    throw new ReleaseRefError(`${tag} must be strictly newer than ${highest.tag}`);
  const baseCommit = resolveCommit(`refs/tags/${baseTag}^{commit}`);
  requireAncestor(baseCommit, "origin/main", `${baseTag} (${baseCommit}) is not on origin/main`);
  const sourceCommit = checkedSource();
  if (sourceCommit === baseCommit)
    throw new ReleaseRefError("Hotfix must be a strict descendant of base_tag");
  requireAncestor(baseCommit, sourceCommit, `${tag} must descend from ${baseTag}`);
  const diff = git(
    "diff",
    "--name-only",
    "--no-renames",
    "-z",
    `${baseCommit}..${sourceCommit}`,
    "--",
  );
  if (!diff.endsWith("\0") || diff.length < 2)
    throw new ReleaseRefError("Empty or incomplete hotfix diff");
  const forbidden: string[] = [];
  for (const path of diff.slice(0, -1).split("\0")) {
    const reason = isForbiddenHotfixPath(path);
    if (reason) forbidden.push(`${JSON.stringify(path)}: ${reason}`);
  }
  if (forbidden.length)
    throw new ReleaseRefError(`Forbidden hotfix paths:\n${forbidden.join("\n")}`);
  return { releaseKind, version, sourceCommit, baseTag, baseCommit };
}

if (import.meta.main) {
  try {
    const { values } = parseArgs({
      options: {
        repo: { type: "string", default: process.cwd() },
        tag: { type: "string", default: "" },
        "release-kind": { type: "string", default: "normal" },
        "base-tag": { type: "string", default: "" },
        "dry-run": { type: "boolean", default: false },
        "github-ref": { type: "string" },
        "require-head-match": { type: "boolean", default: false },
        "fetch-origin": { type: "boolean", default: false },
      },
    });
    console.log(
      JSON.stringify(
        verifyReleaseRef({
          repositoryRoot: values.repo,
          tag: values.tag,
          releaseKind: parseReleaseKind(values["release-kind"]),
          baseTag: values["base-tag"],
          dryRun: values["dry-run"],
          requireHeadMatch: values["require-head-match"],
          fetchOrigin: values["fetch-origin"],
          ...(values["github-ref"] === undefined ? {} : { githubRef: values["github-ref"] }),
        }),
      ),
    );
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
