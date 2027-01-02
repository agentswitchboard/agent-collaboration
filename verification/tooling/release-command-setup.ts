import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export interface ReleaseCommandFixtureOptions {
  readonly sessionsVersion?: string;
  readonly extraLibrary?: string;
}

export function releaseCommandFixture(
  root: string,
  options: ReleaseCommandFixtureOptions = {},
): {
  readonly environment: NodeJS.ProcessEnv;
  readonly formula: string;
  readonly log: string;
  readonly sha256: string;
} {
  const fixture = new URL("./fixtures/release-command-fixture.ts", import.meta.url).pathname;
  mkdirSync(join(root, "bin"));
  mkdirSync(join(root, "tap/Formula"), { recursive: true });
  for (const name of ["git", "gh", "brew", "ruby", "tar", "file", "codesign", "otool"])
    symlinkSync(fixture, join(root, "bin", name));
  const formula = join(root, "tap/Formula/codex-router.rb");
  writeFileSync(
    formula,
    readFileSync(new URL("./fixtures/current-formula.rb", import.meta.url), "utf8").replaceAll(
      "v0.1.102",
      "v0.1.101",
    ),
  );
  const log = join(root, "commands.jsonl");
  const asset = "public release fixture bytes";
  const plan = join(root, "plan.json");
  writeFileSync(
    plan,
    JSON.stringify({
      root,
      log,
      version: "0.1.102",
      sessionsVersion: options.sessionsVersion ?? "0.1.102",
      extraLibrary: options.extraLibrary,
      commit: "be7e61e8bca32ebac172eb743e8064d2c7d6ffe7",
      asset,
    }),
  );
  return {
    formula,
    log,
    sha256: createHash("sha256").update(asset).digest("hex"),
    environment: {
      ...process.env,
      PATH: `${join(root, "bin")}:${process.env.PATH ?? ""}`,
      RELEASE_COMMAND_FIXTURE: plan,
    },
  };
}
