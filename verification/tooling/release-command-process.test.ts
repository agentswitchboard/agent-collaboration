import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { z } from "zod";
import { releaseCommandFixture } from "./release-command-setup.ts";

const loggedCommandSchema = z.object({
  tool: z.string(),
  args: z.array(z.string()),
});
type LoggedCommand = z.infer<typeof loggedCommandSchema>;

const forbiddenBrewSubcommands = new Set([
  "install",
  "upgrade",
  "reinstall",
  "uninstall",
  "test",
  "linkage",
  "--prefix",
  "list",
]);

function readLoggedCommands(logPath: string): readonly LoggedCommand[] {
  return readFileSync(logPath, "utf8")
    .trim()
    .split("\n")
    .filter((line) => line.length > 0)
    .map((line) => loggedCommandSchema.parse(JSON.parse(line)));
}

function assertTempDirsCleaned(commands: readonly LoggedCommand[]): void {
  const tarCommand = commands.find((entry) => entry.tool === "tar");
  assert.ok(tarCommand !== undefined, "expected tar invocation to record temp paths");
  const archivePath = tarCommand.args[tarCommand.args.indexOf("-xzf") + 1];
  const stagingDirectory = tarCommand.args[tarCommand.args.indexOf("-C") + 1];
  assert.ok(archivePath !== undefined);
  assert.ok(stagingDirectory !== undefined);
  assert.equal(existsSync(dirname(archivePath)), false);
  assert.equal(existsSync(stagingDirectory), false);
}

function assertSuccessfulPublishCommands(
  commands: readonly LoggedCommand[],
  kind: "normal" | "hotfix",
): void {
  assert.equal(
    commands.some(
      (entry) =>
        entry.tool === "git" &&
        entry.args.slice(0, 4).join(" ") === "diff --name-only --no-renames -z",
    ),
    kind === "hotfix",
  );
  assert.ok(
    commands.some(
      (entry) =>
        entry.tool === "brew" && entry.args.join(" ") === "style shravansunder/taps/codex-router",
    ),
  );
  assert.ok(
    commands.some(
      (entry) =>
        entry.tool === "brew" &&
        entry.args.join(" ") === "audit --strict shravansunder/taps/codex-router",
    ),
  );
  assert.ok(
    commands.some(
      (entry) => entry.tool === "tar" && entry.args[0] === "-xzf" && entry.args[2] === "-C",
    ),
  );
  assert.equal(
    commands.filter((entry) => entry.tool === "otool" && entry.args[0] === "-L").length,
    3,
  );
  assert.equal(
    commands.filter(
      (entry) =>
        entry.tool === "codesign" && entry.args[0] === "--verify" && entry.args[1] === "--strict",
    ).length,
    3,
  );
  assert.equal(
    commands.filter((entry) => entry.tool === "codesign" && entry.args[0] === "-dv").length,
    3,
  );
  assert.deepEqual(
    commands.filter(
      (entry) =>
        entry.tool === "brew" &&
        entry.args[0] !== undefined &&
        forbiddenBrewSubcommands.has(entry.args[0]),
    ),
    [],
  );
  assert.ok(
    commands.some(
      (entry) =>
        entry.tool === "git" && entry.args.join(" ") === "commit --quiet -m codex-router 0.1.102",
    ),
  );
  assert.ok(!commands.some((entry) => entry.tool === "git" && entry.args[0] === "push"));
}

for (const kind of ["normal", "hotfix"] as const) {
  test(`local publisher CLI completes the ${kind} release through isolated command executables`, (): void => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "release-commands-")));
    try {
      const fixture = releaseCommandFixture(root);
      const result = spawnSync(
        process.execPath,
        [
          new URL("./publish-homebrew-tap-local.ts", import.meta.url).pathname,
          "--version",
          "0.1.102",
          ...(kind === "hotfix" ? ["--release-kind", "hotfix", "--base-tag", "v0.1.101"] : []),
          "--no-push",
        ],
        { env: fixture.environment, encoding: "utf8" },
      );
      assert.equal(result.status, 0, result.stderr);
      const output = readFileSync(fixture.formula, "utf8");
      assert.ok(output.includes(`  sha256 "${fixture.sha256}"`));
      assert.ok(output.includes("v0.1.102/codex-router-v0.1.102-aarch64-apple-darwin.tar.gz"));
      assert.match(
        result.stdout,
        /committed locally, not pushed \(--no-push\); validated formula and staged binaries without modifying installed Homebrew binaries\./,
      );
      assert.match(
        result.stdout,
        /Installed Homebrew binaries and the running production Router were not modified/,
      );
      const commands = readLoggedCommands(fixture.log);
      assertSuccessfulPublishCommands(commands, kind);
      assertTempDirsCleaned(commands);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}

test("local publisher restores the formula when staged sessions validation fails", (): void => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "release-commands-failure-")));
  try {
    const fixture = releaseCommandFixture(root, { sessionsVersion: "0.1.101" });
    const result = spawnSync(
      process.execPath,
      [
        new URL("./publish-homebrew-tap-local.ts", import.meta.url).pathname,
        "--version",
        "0.1.102",
        "--no-push",
      ],
      { env: fixture.environment, encoding: "utf8" },
    );
    assert.equal(result.status, 1);
    assert.match(
      result.stderr,
      /publish failed: staged archive reported 'agent-sessions 0\.1\.101', expected agent-sessions 0\.1\.102/,
    );
    const commands = readLoggedCommands(fixture.log);
    assert.ok(
      commands.some(
        (entry) =>
          entry.tool === "git" &&
          entry.args.join(" ") === "checkout HEAD -- Formula/codex-router.rb",
      ),
    );
    assert.ok(!commands.some((entry) => entry.tool === "git" && entry.args[0] === "commit"));
    assert.ok(!commands.some((entry) => entry.tool === "git" && entry.args[0] === "push"));
    assertTempDirsCleaned(commands);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("local publisher restores the formula when staged linkage includes a non-system dylib", (): void => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "release-commands-linkage-failure-")));
  try {
    const extraLibrary = "/opt/homebrew/opt/openssl@3/lib/libssl.3.dylib";
    const fixture = releaseCommandFixture(root, { extraLibrary });
    const result = spawnSync(
      process.execPath,
      [
        new URL("./publish-homebrew-tap-local.ts", import.meta.url).pathname,
        "--version",
        "0.1.102",
        "--no-push",
      ],
      { env: fixture.environment, encoding: "utf8" },
    );
    assert.equal(result.status, 1);
    assert.ok(
      result.stderr.includes(extraLibrary),
      `expected stderr to name ${extraLibrary}, got: ${result.stderr}`,
    );
    const commands = readLoggedCommands(fixture.log);
    assert.ok(
      commands.some(
        (entry) =>
          entry.tool === "git" &&
          entry.args.join(" ") === "checkout HEAD -- Formula/codex-router.rb",
      ),
    );
    assert.ok(!commands.some((entry) => entry.tool === "git" && entry.args[0] === "commit"));
    assert.ok(!commands.some((entry) => entry.tool === "git" && entry.args[0] === "push"));
    assertTempDirsCleaned(commands);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
