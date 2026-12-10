import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import type { ChildProcessWithoutNullStreams, SpawnSyncReturns } from "node:child_process";
import { once } from "node:events";
import {
  chmodSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative } from "node:path";
import process from "node:process";
import { createInterface } from "node:readline";
import { test } from "node:test";
import type { TestContext } from "node:test";
import { fileURLToPath } from "node:url";

const launcher = fileURLToPath(new URL("../agy-profiles.ts", import.meta.url));
const fixture = fileURLToPath(new URL("fixtures/agy-profile-child.ts", import.meta.url));
const nativeToken = "antigravity-oauth-token";

interface Sandbox {
  readonly directory: string;
  readonly home: string;
  readonly root: string;
}

function makeSandbox(context: TestContext): Sandbox {
  const directory = mkdtempSync(join(tmpdir(), "agy-profile-test-"));
  context.after((): void => {
    rmSync(directory, { recursive: true, force: true });
  });
  const home = join(directory, "home");
  mkdirSync(home, { mode: 0o700 });
  return { directory, home, root: join(home, ".codex-router", "agy-profiles") };
}

function fakeChildEnvironment(sandbox: Sandbox): NodeJS.ProcessEnv {
  return {
    PATH: `${dirname(process.execPath)}:${process.env.PATH ?? ""}`,
    HOME: sandbox.home,
    USERPROFILE: sandbox.home,
    SSH_AUTH_SOCK: "fixture-ssh-agent",
    AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "0",
    AGY_ACCOUNT: "overridden",
    GEMINI_HOME: "overridden",
    GEMINI_API_KEY: "overridden",
    GOOGLE_APPLICATION_CREDENTIALS: "overridden",
    ANTIGRAVITY_API_KEY: "overridden",
    GCLOUD_PROJECT: "overridden",
    CLOUDSDK_CONFIG: "overridden",
  };
}

function runLauncher(
  sandbox: Sandbox,
  args: readonly string[],
  env: NodeJS.ProcessEnv = {},
): SpawnSyncReturns<string> {
  const result = spawnSync(process.execPath, [launcher, ...args], {
    env: { ...fakeChildEnvironment(sandbox), ...env },
    encoding: "utf8",
    timeout: 5000,
  });
  assert.ifError(result.error);
  return result;
}

function installFixtureToken(directory: string, mode = 0o600): string {
  const appData = join(directory, ".gemini", "antigravity-cli");
  mkdirSync(appData, { recursive: true, mode: 0o700 });
  const token = join(appData, nativeToken);
  writeFileSync(token, "fake token contents, deliberately not OAuth JSON", { mode });
  return token;
}

function assertRefusal(result: SpawnSyncReturns<string>, reason: RegExp): void {
  assert.equal(result.status, 1);
  assert.equal(result.stdout, "", "refusal must not emit native child output or a partial list");
  assert.match(result.stderr, reason);
}

function assertNativeOutput(output: string, argv: readonly string[], home: string): void {
  const observed: unknown = JSON.parse(output);
  assert.ok(observed !== null && typeof observed === "object");
  assert.ok("argv" in observed && "authOverrides" in observed);
  assert.deepEqual(observed.argv, argv, "native argv must keep the selected profile path");
  assert.deepEqual(
    observed.authOverrides,
    { AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1" },
    "every child must force file-token storage and scrub inherited auth overrides",
  );
  assert.deepEqual(observed, {
    argv,
    authOverrides: { AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1" },
    home,
    userProfile: home,
    sshAgent: "fixture-ssh-agent",
  });
}

function acpArguments(geminiDirectory: string): string[] {
  return [
    "acp",
    "--gemini-dir",
    geminiDirectory,
    "--app-data-dir",
    "antigravity-cli",
    "--disable-telemetry",
  ];
}

test("empty list is read-only and later lists signed-in presence in order", (context) => {
  const sandbox = makeSandbox(context);
  const missing = runLauncher(sandbox, ["list"]);
  assert.equal(missing.status, 0);
  assert.equal(missing.stdout, "");
  assert.equal(missing.stderr, "");
  assert.deepEqual(readdirSync(sandbox.home), []);

  installFixtureToken(join(sandbox.root, "zebra"));
  mkdirSync(join(sandbox.root, "alpha"), { mode: 0o700 });
  const listed = runLauncher(sandbox, ["list"]);
  assert.equal(listed.status, 0);
  assert.equal(listed.stdout, "alpha\tnot signed in\nzebra\tsigned in\n");
  assert.equal(listed.stderr, "");
  assert.deepEqual(readdirSync(join(sandbox.root, "alpha")), []);
});

test("login creates private directories and retries before a token exists", (context) => {
  const sandbox = makeSandbox(context);
  const profile = "profile-2";
  const args = ["login", profile, "--agy", fixture];
  const geminiPath = `.codex-router/agy-profiles/${profile}/.gemini`;
  const expected = acpArguments(geminiPath);
  expected.splice(1, 0, "--login");

  for (const attempt of [runLauncher(sandbox, args), runLauncher(sandbox, args)]) {
    assert.equal(attempt.status, 0);
    assert.equal(attempt.stderr, "");
    assertNativeOutput(attempt.stdout, expected, sandbox.home);
  }
  for (const directory of [
    ".codex-router",
    ".codex-router/agy-profiles",
    `.codex-router/agy-profiles/${profile}`,
    geminiPath,
    `${geminiPath}/antigravity-cli`,
  ]) {
    const metadata = lstatSync(join(sandbox.home, directory));
    assert.equal(metadata.mode & 0o7777, 0o700);
    assert.equal(metadata.uid, process.getuid?.());
  }

  const token = installFixtureToken(join(sandbox.root, profile));
  const before = lstatSync(token);
  assertRefusal(runLauncher(sandbox, args), /profile already signed in/);
  assert.deepEqual(lstatSync(token), before);
});

test("native usage projects HOME and USERPROFILE onto each selected profile", (context) => {
  const sandbox = makeSandbox(context);
  for (const profile of ["alpha", "bravo"]) {
    const profileHome = join(sandbox.root, profile);
    installFixtureToken(profileHome);
    const result = runLauncher(sandbox, [
      "usage",
      profile,
      "--root",
      sandbox.root,
      "--agy",
      fixture,
    ]);
    assert.equal(result.status, 0);
    assert.equal(result.stderr, "");
    assertNativeOutput(result.stdout, ["usage", "--json"], realpathSync(profileHome));
  }
  assert.deepEqual(readdirSync(sandbox.home), [".codex-router"]);
  assert.deepEqual(readdirSync(join(sandbox.root, "alpha")), [".gemini"]);
  assert.deepEqual(readdirSync(join(sandbox.root, "bravo")), [".gemini"]);
});

test("invalid commands, names and flags fail before creating a profile or starting agy", (context) => {
  const sandbox = makeSandbox(context);
  const invalid = [
    [],
    ["switch", "alpha"],
    ["list", "alpha"],
    ["list", "--agy", fixture],
    ["login"],
    ...[
      "",
      ".",
      "..",
      "../alpha",
      "alpha/bravo",
      "alpha\\bravo",
      "Upper",
      "_alpha",
      "-alpha",
      "sp ace",
      "a\n",
      "é",
      "a".repeat(49),
    ].map((name) => ["login", name, "--agy", fixture]),
    ["login", "alpha", "--agy", ""],
    ["login", "alpha", "--agy"],
    ["login", "alpha", "--agy", fixture, "--agy", fixture],
    ["login", "alpha", "--root", sandbox.root, "--root", sandbox.root],
    ["login", "alpha", "--agy", fixture, "--gemini-dir", "default"],
    ["login", "alpha", "--agy", "--unknown"],
    ["login", "alpha", "--", "anything"],
  ];
  for (const args of invalid) {
    assertRefusal(runLauncher(sandbox, args), /invalid |unknown or duplicate/);
  }
  assert.deepEqual(readdirSync(sandbox.home), []);

  const longestName = `0${"a".repeat(45)}_-`;
  assert.equal(runLauncher(sandbox, ["login", longestName, "--agy", fixture]).status, 0);
});

test("ROOT stays below canonical HOME and HOME aliases preserve native relative argv", (context) => {
  const sandbox = makeSandbox(context);
  const alias = join(sandbox.directory, "alias");
  symlinkSync(sandbox.directory, alias, "dir");
  const aliasHome = join(alias, "home");
  const realHome = realpathSync(sandbox.home);
  const canonicalRoot = join(realHome, "private-profiles");
  installFixtureToken(join(canonicalRoot, "alpha"));

  const first = runLauncher(sandbox, ["acp", "alpha", "--root", canonicalRoot, "--agy", fixture], {
    HOME: aliasHome,
    USERPROFILE: aliasHome,
  });
  assert.equal(first.status, 0);
  assertNativeOutput(first.stdout, acpArguments("private-profiles/alpha/.gemini"), aliasHome);
  const second = runLauncher(sandbox, [
    "acp",
    "alpha",
    "--root",
    join(aliasHome, "private-profiles"),
    "--agy",
    fixture,
  ]);
  assert.equal(second.status, 0);
  assertNativeOutput(second.stdout, acpArguments("private-profiles/alpha/.gemini"), sandbox.home);

  for (const root of [
    sandbox.home,
    aliasHome,
    sandbox.directory,
    `${sandbox.home}/unused/../private-profiles`,
  ]) {
    assertRefusal(
      runLauncher(sandbox, ["login", "alpha", "--root", root, "--agy", fixture]),
      /unsafe profile path/,
    );
  }
  for (const home of [undefined, "", "relative"]) {
    assertRefusal(runLauncher(sandbox, ["list"], { HOME: home }), /expected an absolute HOME/);
  }
  if (process.platform === "darwin" && realpathSync("/var") === "/private/var") {
    const absentRoot = join("/private/var", basename(sandbox.directory));
    const throughVarAlias = runLauncher(sandbox, ["list", "--root", absentRoot], { HOME: "/var" });
    assert.equal(throughVarAlias.status, 0);
    assert.equal(throughVarAlias.stdout, "");
    if (lstatSync("/private/var").uid !== process.getuid?.()) {
      const foreignAncestor = runLauncher(sandbox, ["list", "--root", absentRoot], {
        HOME: "/private",
      });
      assertRefusal(foreignAncestor, /unsafe profile path/);
    }
  }
  assert.deepEqual(readdirSync(sandbox.home), ["private-profiles"]);
});

test("existing root ancestors may be 0755 but every profile directory must be 0700", (context) => {
  const sandbox = makeSandbox(context);
  const profile = join(sandbox.root, "alpha");
  const token = installFixtureToken(profile);
  chmodSync(dirname(sandbox.root), 0o755);
  const args = ["acp", "alpha", "--agy", fixture];
  assert.equal(runLauncher(sandbox, args).status, 0);

  for (const directory of [sandbox.root, profile, join(profile, ".gemini"), dirname(token)]) {
    chmodSync(directory, 0o755);
    assertRefusal(runLauncher(sandbox, args), /unsafe profile path/);
    assert.equal(lstatSync(directory).mode & 0o7777, 0o755, "unsafe directory is never repaired");
    chmodSync(directory, 0o700);
  }
});

test("refuses symlinks at every segment below HOME, even to an otherwise valid profile", (context) => {
  const sandbox = makeSandbox(context);
  const realRoot = join(sandbox.home, "real-profiles");
  const token = installFixtureToken(join(realRoot, "alpha"));
  const scopes = [
    {
      link: join(sandbox.home, "ancestor-link"),
      target: sandbox.home,
      root: join(sandbox.home, "ancestor-link", "real-profiles"),
      profile: "alpha",
    },
    {
      link: join(sandbox.home, "root-link"),
      target: realRoot,
      root: join(sandbox.home, "root-link"),
      profile: "alpha",
    },
    {
      link: join(realRoot, "profile-link"),
      target: join(realRoot, "alpha"),
      root: realRoot,
      profile: "profile-link",
    },
  ];
  for (const scope of scopes) {
    symlinkSync(scope.target, scope.link, "dir");
    assertRefusal(
      runLauncher(sandbox, ["acp", scope.profile, "--root", scope.root, "--agy", fixture]),
      /unsafe profile path/,
    );
  }

  for (const component of [".gemini", ".gemini/antigravity-cli"]) {
    const profileHome = join(realRoot, component === ".gemini" ? "gemini-link" : "app-link");
    const linkPath = join(profileHome, component);
    mkdirSync(dirname(linkPath), { recursive: true, mode: 0o700 });
    symlinkSync(join(realRoot, "alpha", component), linkPath, "dir");
    assertRefusal(
      runLauncher(sandbox, [
        "login",
        relative(realRoot, profileHome),
        "--root",
        realRoot,
        "--agy",
        fixture,
      ]),
      /unsafe profile path/,
    );
  }

  const linkToken = installFixtureToken(join(realRoot, "token-link"));
  rmSync(linkToken);
  symlinkSync(token, linkToken, "file");
  assertRefusal(
    runLauncher(sandbox, ["usage", "token-link", "--root", realRoot, "--agy", fixture]),
    /unsafe profile path/,
  );
  assertRefusal(
    runLauncher(sandbox, ["login", "token-link", "--root", realRoot, "--agy", fixture]),
    /unsafe profile path/,
  );
  assert.ok(lstatSync(linkToken).isSymbolicLink());
});

test("missing tokens refuse ACP and usage, while unsafe tokens also block login and list", (context) => {
  const sandbox = makeSandbox(context);
  mkdirSync(join(sandbox.root, "empty"), { recursive: true, mode: 0o700 });
  for (const command of ["acp", "usage"]) {
    assertRefusal(
      runLauncher(sandbox, [command, "empty", "--agy", fixture]),
      /profile is not signed in/,
    );
  }

  installFixtureToken(join(sandbox.root, "alpha"));
  const token = installFixtureToken(join(sandbox.root, "wide"), 0o644);
  for (const command of ["login", "acp", "usage"]) {
    assertRefusal(runLauncher(sandbox, [command, "wide", "--agy", fixture]), /unsafe profile path/);
  }
  assertRefusal(runLauncher(sandbox, ["list"]), /unsafe profile path/);

  chmodSync(token, 0o600);
  writeFileSync(token, "");
  assertRefusal(runLauncher(sandbox, ["login", "wide", "--agy", fixture]), /unsafe profile path/);
  assert.equal(lstatSync(token).size, 0);

  rmSync(token);
  mkdirSync(token, { mode: 0o700 });
  assertRefusal(runLauncher(sandbox, ["acp", "wide", "--agy", fixture]), /unsafe profile path/);
  rmSync(token, { recursive: true });
  mkdirSync(join(sandbox.root, "zzz-invalid!"), { mode: 0o700 });
  assertRefusal(runLauncher(sandbox, ["list"]), /unsafe profile path/);
});

test("passes native streams and nonzero exit through and bounds child startup errors", (context) => {
  const sandbox = makeSandbox(context);
  installFixtureToken(join(sandbox.root, "alpha"));
  const pathBin = join(sandbox.directory, "bin");
  mkdirSync(pathBin, { mode: 0o700 });
  symlinkSync(fixture, join(pathBin, "agy"), "file");
  const result = runLauncher(sandbox, ["acp", "alpha"], {
    PATH: `${pathBin}:${fakeChildEnvironment(sandbox).PATH}`,
    PROFILE_FIXTURE_EXIT: "37",
    PROFILE_FIXTURE_STDERR: "native fixture diagnostic\n",
  });
  assert.equal(result.status, 37);
  assert.equal(result.stderr, "native fixture diagnostic\n");
  assertNativeOutput(
    result.stdout,
    acpArguments(".codex-router/agy-profiles/alpha/.gemini"),
    sandbox.home,
  );

  const missingExecutable = join(sandbox.directory, "private-executable");
  const failed = runLauncher(sandbox, ["acp", "alpha", "--agy", missingExecutable]);
  assertRefusal(failed, /could not start agy child/);
  assert.ok(!failed.stderr.includes(missingExecutable));
});

interface RetainedChild {
  readonly wrapper: ChildProcessWithoutNullStreams;
  readonly stdout: ReturnType<typeof createInterface>;
  readonly stderr: ReturnType<typeof createInterface>;
  readonly closed: Promise<unknown[]>;
}

function startRetainedChild(
  sandbox: Sandbox,
  profile: string,
  context: TestContext,
): RetainedChild {
  installFixtureToken(join(sandbox.root, profile));
  const wrapper = spawn(process.execPath, [launcher, "acp", profile, "--agy", fixture], {
    env: { ...fakeChildEnvironment(sandbox), PROFILE_FIXTURE_WAIT: "1" },
    stdio: "pipe",
  });
  const closed = once(wrapper, "close");
  context.after(async (): Promise<void> => {
    wrapper.stdin.end();
    await closed;
  });
  return {
    wrapper,
    closed,
    stdout: createInterface({ input: wrapper.stdout }),
    stderr: createInterface({ input: wrapper.stderr }),
  };
}

function nextLine(
  stream: ReturnType<typeof createInterface>,
  signal: AbortSignal,
): Promise<unknown[]> {
  return once(stream, "line", { signal });
}

test(
  "interleaved ACP profiles retain distinct roots and each cancellation waits for its own child",
  { timeout: 6000 },
  async (context) => {
    const sandbox = makeSandbox(context);
    const alpha = startRetainedChild(sandbox, "alpha", context);
    const bravo = startRetainedChild(sandbox, "bravo", context);
    const [[alphaReady], [bravoReady]] = await Promise.all([
      nextLine(alpha.stdout, context.signal),
      nextLine(bravo.stdout, context.signal),
    ]);
    assert.ok(typeof alphaReady === "string");
    assert.ok(typeof bravoReady === "string");
    assertNativeOutput(
      alphaReady,
      acpArguments(".codex-router/agy-profiles/alpha/.gemini"),
      sandbox.home,
    );
    assertNativeOutput(
      bravoReady,
      acpArguments(".codex-router/agy-profiles/bravo/.gemini"),
      sandbox.home,
    );

    for (const { child, signal } of [
      { child: alpha, signal: "SIGINT" },
      { child: bravo, signal: "SIGTERM" },
    ] as const) {
      const notice = nextLine(child.stderr, context.signal);
      assert.ok(child.wrapper.kill(signal));
      assert.deepEqual(await notice, [`received ${signal}`]);
      assert.equal(child.wrapper.signalCode, null, "wrapper must wait for its child to exit");
      assert.equal(child.wrapper.exitCode, null);
      child.wrapper.stdin.end();
      assert.deepEqual(await child.closed, [null, signal]);

      if (child === alpha) {
        const echo = nextLine(bravo.stdout, context.signal);
        bravo.wrapper.stdin.write("bravo remains attached\n");
        assert.deepEqual(await echo, ["bravo remains attached"]);
      }
    }
  },
);
