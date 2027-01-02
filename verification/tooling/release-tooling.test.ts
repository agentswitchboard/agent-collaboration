import assert from "node:assert/strict";
import {
  chmodSync,
  existsSync,
  readFileSync,
  mkdtempSync,
  writeFileSync,
  statSync,
  rmSync,
} from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { test } from "node:test";
import { z } from "zod";
import { compilerEnvironment } from "./sqlx-compiler-environment.ts";
import { countPhysicalLines } from "./check-source-sizes.ts";
import { updateCodexRouterFormula, updateFormulaFile } from "./update-homebrew-formula.ts";
import {
  installedExecutables,
  PublishError,
  verifyTaggedCommit,
  publishedAssetSha256,
  releaseAssetName,
  releaseSignatureProblem,
  unexpectedLinkageLibraries,
  validateStagedRelease,
  workspaceVersion,
} from "./publish-homebrew-tap-local.ts";
import type { CommandResult, CommandRunner } from "./process-command.ts";

const expectedSchema = z.union([z.object({ result: z.string() }), z.object({ error: z.string() })]);
const baselineSchema = z.object({
  sourceCommit: z.string(),
  formulaCases: z.array(
    z.object({
      formula: z.string(),
      release: z.object({ version: z.string(), sha256: z.string(), source_commit: z.string() }),
      expected: expectedSchema,
    }),
  ),
  wrappers: z.array(
    z.object({
      kind: z.enum(["package", "sqlite"]),
      environment: z.record(z.string(), z.string()),
      expected: z.record(z.string(), z.string()),
    }),
  ),
  lineCases: z.array(z.object({ hex: z.string(), expected: z.number() })),
  assetCases: z.array(
    z.object({ release: z.unknown(), name: z.string(), expected: expectedSchema }),
  ),
});
const baselines = baselineSchema.parse(
  JSON.parse(readFileSync(new URL("./fixtures/tooling-baselines.json", import.meta.url), "utf8")),
);

function observedResult(operation: () => string): z.infer<typeof expectedSchema> {
  try {
    return { result: operation() };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
}

for (const [index, entry] of baselines.formulaCases.entries()) {
  test(`formula output matches the original release updater, case ${index}`, (): void => {
    const release = {
      version: entry.release.version,
      sha256: entry.release.sha256,
      sourceCommit: entry.release.source_commit,
    };
    assert.deepEqual(
      observedResult(() => updateCodexRouterFormula(entry.formula, release)),
      entry.expected,
    );
  });
}

for (const [index, entry] of baselines.wrappers.entries()) {
  test(`compiler environment matches original ${entry.kind} wrapper, case ${index}`, (): void => {
    assert.deepEqual(compilerEnvironment(entry.environment, entry.kind), entry.expected);
  });
}

for (const [index, entry] of baselines.lineCases.entries()) {
  test(`physical line count matches original byte input, case ${index}`, (): void => {
    assert.equal(countPhysicalLines(Buffer.from(entry.hex, "hex")), entry.expected);
  });
}

for (const [index, entry] of baselines.assetCases.entries()) {
  test(`release digest validation matches original, case ${index}`, (): void => {
    assert.deepEqual(
      observedResult(() => publishedAssetSha256(entry.release, entry.name)),
      entry.expected,
    );
  });
}

test("the formula installs only the three current executables, removing either retired updater", (): void => {
  // Arrange
  const current = readFileSync(new URL("./fixtures/current-formula.rb", import.meta.url), "utf8");
  const formerLine = '    bin.install "codex-router-board-upgrade"\n';
  const updateLine = '    bin.install "agent-router-update"\n';
  const release = { version: "0.1.103", sha256: "b".repeat(64), sourceCommit: "c".repeat(40) };
  const formulas = {
    "former importer only": current,
    "no importer line": current.replace(formerLine, ""),
    "both importer lines": current.replace(formerLine, `${formerLine}${updateLine}`),
    "current importer only": current.replace(formerLine, updateLine),
  };

  for (const [name, formula] of Object.entries(formulas)) {
    // Act
    const updated = updateCodexRouterFormula(formula, release);

    // Assert
    const installs = updated.match(/^ {4}bin\.install "[^"]+"$/gm);
    assert.deepEqual(
      installs,
      [
        '    bin.install "codex-router"',
        '    bin.install "agent-collaboration"',
        '    bin.install "agent-sessions"',
      ],
      name,
    );
  }
});

test("formula writes preserve permissions and a repeated release is idempotent", (): void => {
  const directory = mkdtempSync(join(tmpdir(), "formula-write-"));
  try {
    const formulaPath = join(directory, "formula.rb");
    const original = readFileSync(
      new URL("./fixtures/current-formula.rb", import.meta.url),
      "utf8",
    );
    writeFileSync(formulaPath, original);
    chmodSync(formulaPath, 0o640);
    const release = { version: "0.1.103", sha256: "b".repeat(64), sourceCommit: "c".repeat(40) };
    assert.equal(updateFormulaFile(formulaPath, release), true);
    assert.equal(statSync(formulaPath).mode & 0o777, 0o640);
    assert.equal(updateFormulaFile(formulaPath, release), false);
    assert.equal(readFileSync(formulaPath, "utf8"), updateCodexRouterFormula(original, release));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("workspace version ignores dependency versions and refuses non-workspace manifests", (): void => {
  assert.equal(
    workspaceVersion(
      '[package]\nversion = "9.9.9"\n[workspace.package]\nedition = "2024"\nversion = "0.1.102"\n[workspace.dependencies]\nversion_check = "9.9.9"\n',
    ),
    "0.1.102",
  );
  assert.throws(
    () => workspaceVersion('[package]\nversion = "1.0.0"\n'),
    /no \[workspace.package\] version/,
  );
  assert.equal(releaseAssetName("0.1.102"), "codex-router-v0.1.102-aarch64-apple-darwin.tar.gz");
});

test("release signatures require both the fixed release identifier and team", (): void => {
  assert.equal(
    releaseSignatureProblem(
      "Identifier=dev.shravansunder.agent-sessions\nTeamIdentifier=974QD84WVC\n",
      "agent-sessions",
    ),
    undefined,
  );
  for (const details of [
    "Identifier=agent_sessions-hash\nTeamIdentifier=not set\n",
    "Identifier=dev.shravansunder.agent-sessions.debug\nTeamIdentifier=974QD84WVC\n",
    "Identifier=dev.shravansunder.agent-sessions\nTeamIdentifier=AAAAAAAAAA\n",
  ])
    assert.notEqual(releaseSignatureProblem(details, "agent-sessions"), undefined);
});

test("unexpectedLinkageLibraries accepts system libraries and flags non-system or traversal paths", (): void => {
  const systemOnly = [
    "/tmp/codex-router-staged-123/codex-router:",
    "\t/System/Library/Frameworks/Security.framework/Versions/A/Security (compatibility version 1.0.0, current version 61901.100.129)",
    "\t/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation (compatibility version 150.0.0, current version 3603.0.0)",
    "",
    "\t/usr/lib/libiconv.2.dylib (compatibility version 7.0.0, current version 7.0.0)",
    "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)",
  ].join("\r\n");
  assert.deepEqual(unexpectedLinkageLibraries(systemOnly), []);

  const withUnexpected = [
    "/tmp/codex-router-staged-123/codex-router:",
    "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)",
    "\t/opt/homebrew/opt/openssl@3/lib/libssl.3.dylib (compatibility version 3.0.0, current version 3.0.0)",
    "\t@rpath/libcustom.dylib (compatibility version 1.0.0, current version 1.0.0)",
    "\t/usr/local/lib/libfoo.dylib (compatibility version 1.0.0, current version 1.0.0)",
    "\t/usr/lib/../opt/homebrew/libbar.dylib (compatibility version 1.0.0, current version 1.0.0)",
    "\t/System/Library/./Frameworks/Security.framework/Security (compatibility version 1.0.0, current version 1.0.0)",
  ].join("\n");
  assert.deepEqual(unexpectedLinkageLibraries(withUnexpected), [
    "/opt/homebrew/opt/openssl@3/lib/libssl.3.dylib",
    "@rpath/libcustom.dylib",
    "/usr/local/lib/libfoo.dylib",
    "/usr/lib/../opt/homebrew/libbar.dylib",
    "/System/Library/./Frameworks/Security.framework/Security",
  ]);

  for (const malformed of [
    "",
    "   \n\t\n",
    "/tmp/codex-router-staged-123/codex-router:\n",
    "/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n/usr/lib/libiconv.2.dylib (compatibility version 7.0.0)\n",
    "/tmp/codex-router-staged-123/codex-router:\n\t (compatibility version 1.0.0, current version 1.0.0)\n",
  ]) {
    assert.throws(
      () => unexpectedLinkageLibraries(malformed),
      (error: unknown) => error instanceof PublishError,
    );
  }
});

interface StagedRunnerOverrides {
  readonly sessionsVersion?: string;
  readonly nonArm64Executable?: string;
  readonly codesignVerifyFailExecutable?: string;
  readonly codesignDvFailExecutable?: string;
  readonly badIdentifierExecutable?: string;
  readonly badTeamExecutable?: string;
  readonly unexpectedLibraryExecutable?: string;
}

function createStagedValidationHarness(overrides: StagedRunnerOverrides = {}): {
  readonly calls: string[][];
  readonly getStagingDirectory: () => string | undefined;
  readonly getStagingMode: () => number | undefined;
  readonly runner: CommandRunner;
} {
  const calls: string[][] = [];
  let stagingDirectory: string | undefined;
  let stagingMode: number | undefined;
  const runner: CommandRunner = (command): CommandResult => {
    calls.push([...command]);
    if (command[0] === "tar") {
      stagingDirectory = command[command.indexOf("-C") + 1];
      if (stagingDirectory !== undefined) stagingMode = statSync(stagingDirectory).mode & 0o777;
      return { status: 0, stdout: "", stderr: "" };
    }
    const executable = command.at(-1)?.split("/").at(-1);
    if (command[0] === "file") {
      const arch =
        executable === overrides.nonArm64Executable
          ? "Mach-O 64-bit executable x86_64"
          : "Mach-O 64-bit executable arm64";
      return { status: 0, stdout: `${command[1]}: ${arch}\n`, stderr: "" };
    }
    if (
      command[0] === "codesign" &&
      command[1] === "--verify" &&
      executable === overrides.codesignVerifyFailExecutable
    ) {
      return { status: 1, stdout: "", stderr: "a sealed resource is missing or invalid\n" };
    }
    if (command[0] === "codesign" && command[1] === "-dv") {
      if (executable === overrides.codesignDvFailExecutable)
        return { status: 1, stdout: "", stderr: "code object is not signed at all\n" };
      const identifier =
        executable === overrides.badIdentifierExecutable
          ? `dev.shravansunder.${executable}.debug`
          : `dev.shravansunder.${executable}`;
      const team = executable === overrides.badTeamExecutable ? "AAAAAAAAAA" : "974QD84WVC";
      return {
        status: 0,
        stdout: "",
        stderr: `Identifier=${identifier}\nTeamIdentifier=${team}\n`,
      };
    }
    if (command[0] === "otool" && command[1] === "-L") {
      const lines = [
        `${command[2]}:`,
        "\t/System/Library/Frameworks/Security.framework/Versions/A/Security (compatibility version 1.0.0, current version 61901.100.129)",
        "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1351.0.0)",
      ];
      if (executable === overrides.unexpectedLibraryExecutable) {
        lines.push(
          "\t/opt/homebrew/opt/openssl@3/lib/libssl.3.dylib (compatibility version 3.0.0, current version 3.0.0)",
        );
      }
      return { status: 0, stdout: `${lines.join("\n")}\n`, stderr: "" };
    }
    if (command.at(-1) === "--version") {
      const name = command[0]?.split("/").at(-1);
      const version =
        name === "agent-sessions" ? (overrides.sessionsVersion ?? "0.1.102") : "0.1.102";
      return { status: 0, stdout: `${name} ${version}\n`, stderr: "" };
    }
    return { status: 0, stdout: "", stderr: "" };
  };
  return {
    calls,
    getStagingDirectory: () => stagingDirectory,
    getStagingMode: () => stagingMode,
    runner,
  };
}

test("validateStagedRelease checks formula and all staged binaries without mutating Homebrew", (): void => {
  const harness = createStagedValidationHarness();
  validateStagedRelease("0.1.102", "/tmp/archive.tar.gz", harness.runner);

  const stagingDir = harness.getStagingDirectory();
  assert.ok(stagingDir !== undefined);
  assert.equal(harness.getStagingMode(), 0o700);
  assert.equal(existsSync(stagingDir), false);

  const forbiddenBrew = new Set([
    "install",
    "upgrade",
    "reinstall",
    "uninstall",
    "test",
    "linkage",
    "--prefix",
    "list",
  ]);
  assert.deepEqual(
    harness.calls.filter(
      (call) => call[0] === "brew" && call[1] !== undefined && forbiddenBrew.has(call[1]),
    ),
    [],
  );
  assert.deepEqual(harness.calls[0], ["brew", "style", "shravansunder/taps/codex-router"]);
  assert.deepEqual(harness.calls[1], [
    "brew",
    "audit",
    "--strict",
    "shravansunder/taps/codex-router",
  ]);
  assert.deepEqual(harness.calls[2], ["tar", "-xzf", "/tmp/archive.tar.gz", "-C", stagingDir]);
  for (const executable of installedExecutables) {
    const binary = join(stagingDir, executable);
    assert.ok(harness.calls.some((call) => call[0] === "file" && call[1] === binary));
    assert.ok(
      harness.calls.some(
        (call) => call[0] === "codesign" && call[1] === "--verify" && call.at(-1) === binary,
      ),
    );
    assert.ok(
      harness.calls.some(
        (call) => call[0] === "codesign" && call[1] === "-dv" && call.at(-1) === binary,
      ),
    );
    assert.ok(
      harness.calls.some((call) => call[0] === "otool" && call[1] === "-L" && call[2] === binary),
    );
    assert.ok(harness.calls.some((call) => call[0] === binary && call[1] === "--version"));
  }
});

test("validateStagedRelease fails closed and cleans staging directory on every defect kind", (): void => {
  const cases: readonly {
    readonly name: string;
    readonly overrides: StagedRunnerOverrides;
    readonly expectedError: RegExp;
  }[] = [
    {
      name: "wrong agent-sessions version",
      overrides: { sessionsVersion: "0.1.101" },
      expectedError:
        /staged archive reported 'agent-sessions 0\.1\.101', expected agent-sessions 0\.1\.102/,
    },
    ...installedExecutables.map((executable) => ({
      name: `non-arm64 ${executable}`,
      overrides: { nonArm64Executable: executable },
      expectedError: new RegExp(`staged ${executable} is not an arm64 Mach-O executable`),
    })),
    {
      name: "non-zero codesign -dv",
      overrides: { codesignDvFailExecutable: "agent-collaboration" },
      expectedError: /codesign -dv failed for staged agent-collaboration/,
    },
    {
      name: "wrong signature identifier",
      overrides: { badIdentifierExecutable: "agent-collaboration" },
      expectedError:
        /staged archive contains a binary with the wrong signature: agent-collaboration is not signed as dev\.shravansunder\.agent-collaboration/,
    },
    {
      name: "wrong team signature",
      overrides: { badTeamExecutable: "codex-router" },
      expectedError:
        /staged archive contains a binary with the wrong signature: codex-router is not signed by team 974QD84WVC/,
    },
    {
      name: "non-system dylib linkage",
      overrides: { unexpectedLibraryExecutable: "agent-sessions" },
      expectedError:
        /staged agent-sessions links non-system libraries: \/opt\/homebrew\/opt\/openssl@3\/lib\/libssl\.3\.dylib/,
    },
  ];

  for (const scenario of cases) {
    const harness = createStagedValidationHarness(scenario.overrides);
    assert.throws(
      () => validateStagedRelease("0.1.102", "/tmp/archive.tar.gz", harness.runner),
      (error: unknown) =>
        error instanceof PublishError && scenario.expectedError.test(error.message),
      scenario.name,
    );
    const stagingDir = harness.getStagingDirectory();
    assert.ok(stagingDir !== undefined, scenario.name);
    assert.equal(existsSync(stagingDir), false, scenario.name);
  }
});

test("validateStagedRelease rejects a binary failing codesign --verify and cleans staging directory", (): void => {
  const harness = createStagedValidationHarness({
    codesignVerifyFailExecutable: "agent-collaboration",
  });
  assert.throws(
    () => validateStagedRelease("0.1.102", "/tmp/archive.tar.gz", harness.runner),
    (error: unknown) =>
      error instanceof Error &&
      /codesign --verify --strict --verbose=2 .*agent-collaboration exited 1: a sealed resource is missing or invalid/.test(
        error.message,
      ),
  );
  const stagingDir = harness.getStagingDirectory();
  assert.ok(stagingDir !== undefined);
  assert.equal(existsSync(stagingDir), false);
});

test("publisher fetches main and tags and wraps policy refusals before publication", (): void => {
  const calls: string[][] = [];
  const runner: CommandRunner = (command, options) => {
    assert.equal(options.cwd, "/repo");
    calls.push([...command]);
    return { status: command[1] === "merge-base" ? 1 : 0, stdout: "abc\n", stderr: "" };
  };
  assert.throws(
    () => verifyTaggedCommit("/repo", "v1.0.1", runner),
    (error: unknown) =>
      error instanceof PublishError && error.message.includes("not on origin/main"),
  );
  assert.deepEqual(calls[0], ["git", "fetch", "--quiet", "--tags", "origin", "main"]);
  assert.throws(
    () =>
      verifyTaggedCommit("/repo", "v1.0.1", runner, { releaseKind: "hotfix", baseTag: "v1.0.0" }),
    /v1\.0\.0 .*not on origin\/main/u,
  );
});
