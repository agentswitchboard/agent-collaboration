import assert from "node:assert/strict";
import { execFileSync, spawnSync, type SpawnSyncReturns } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";

const checker = fileURLToPath(new URL("./check-source-sizes.ts", import.meta.url));
const src = "crates/example/src";
const sub = `${src}/sub`;
const integration = "crates/example/tests/integration";
const host = "crates/codex-router-host/src";

interface SourceFixture {
  readonly root: string;
  readonly git: (...args: string[]) => string;
  readonly commit: () => string;
  readonly write: (path: string, contents?: string | Buffer) => void;
  readonly populate: (folder: string, count: number, suffix?: string) => void;
  readonly run: (args?: string[], directory?: string) => SpawnSyncReturns<string>;
}

function sourceFixture(context: TestContext): SourceFixture {
  const root = mkdtempSync(join(tmpdir(), "source-sizes-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  const env = { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" };
  function git(...args: string[]): string {
    return execFileSync("git", args, { cwd: root, env, encoding: "utf8" }).trim();
  }
  function commit(): string {
    git("add", "--all");
    git("commit", "--quiet", "--no-gpg-sign", "--allow-empty", "-m", "Fixture");
    return git("rev-parse", "HEAD");
  }
  function write(path: string, contents: string | Buffer = "// module\n"): void {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), contents);
  }

  git("init", "--quiet");
  git("config", "user.name", "Fixture");
  git("config", "user.email", "fixture@example.invalid");
  commit();
  return {
    root,
    git,
    commit,
    write,
    populate(folder, count, suffix = ".rs"): void {
      for (let i = 1; i <= count; i++) write(`${folder}/file_${i}${suffix}`);
    },
    run(args = ["HEAD"], directory = root): SpawnSyncReturns<string> {
      return spawnSync(process.execPath, [checker, ...args], {
        cwd: directory,
        env,
        encoding: "utf8",
      });
    },
  };
}

function assertQuiet(result: SpawnSyncReturns<string>): void {
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  assert.match(result.stdout, /Source sizes are fine/);
}

test("folders at their limits are quiet and colocated unit tests add no files", (context): void => {
  const fixture = sourceFixture(context);
  fixture.populate(src, 8);
  fixture.populate(src, 8, "_test.rs");
  fixture.populate(sub, 16);
  fixture.populate(integration, 16, "_test.rs");
  for (const path of ["generated/src", "vendor/src", "docs/src", "review/src", `${src}/generated`])
    fixture.populate(path, 17);
  assertQuiet(fixture.run());
});

test("a nested invocation reports every new folder violation in path order", (context): void => {
  const fixture = sourceFixture(context);
  fixture.populate(src, 9);
  fixture.populate(sub, 17);
  fixture.populate(integration, 17, "_test.rs");
  const result = fixture.run(["HEAD"], join(fixture.root, sub));
  assert.equal(result.status, 1, result.stderr);
  assert.deepEqual(result.stderr.trim().split("\n"), [
    `error: ${src} has 9 files, before 0, limit 8. Move code to its own folder or crate.`,
    `error: ${sub} has 17 files, before 0, limit 16. Move code to its own folder or crate.`,
    `error: ${integration} has 17 files, before 0, limit 16. Move code to its own folder or crate.`,
  ]);
});

test("a reduction becomes the new ceiling when it lands on the base", (context): void => {
  const fixture = sourceFixture(context);
  fixture.populate(src, 10);
  const original = fixture.commit();
  assertQuiet(fixture.run([original]));
  unlinkSync(join(fixture.root, src, "file_10.rs"));
  assertQuiet(fixture.run([original]));
  const reduced = fixture.commit();
  fixture.populate(src, 11);
  const growth = fixture.run([original]);
  assert.equal(growth.status, 1);
  assert.match(growth.stderr, /11 files, before 10, limit 8/);
  unlinkSync(join(fixture.root, src, "file_11.rs"));
  const regrowth = fixture.run([reduced]);
  assert.equal(regrowth.status, 1);
  assert.match(regrowth.stderr, /10 files, before 9, limit 8/);
});

test("an unstaged deletion immediately brings nine files back to eight", (context): void => {
  const fixture = sourceFixture(context);
  fixture.populate(src, 9);
  fixture.git("add", src);
  assert.equal(fixture.run().status, 1);
  unlinkSync(join(fixture.root, src, "file_9.rs"));
  assertQuiet(fixture.run());
});

test("crate lib.rs warns from 160 through 200 and fails at 201 lines", (context): void => {
  const fixture = sourceFixture(context);
  const path = `${src}/lib.rs`;
  fixture.write(path, "\n".repeat(159));
  assertQuiet(fixture.run());
  for (const lines of [160, 200]) {
    fixture.write(path, "\n".repeat(lines));
    const result = fixture.run();
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr, `warning: ${path} has ${lines} lines, limit 200.\n`);
  }
  fixture.write(path, "\n".repeat(201));
  const result = fixture.run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /201 lines, before 0, limit 200/);
});

test("an oversized crate lib.rs is quiet unless it grows", (context): void => {
  const fixture = sourceFixture(context);
  const path = `${src}/lib.rs`;
  fixture.write(path, "\n".repeat(250));
  fixture.commit();
  assertQuiet(fixture.run());
  fixture.write(path, "\n".repeat(240));
  assertQuiet(fixture.run());
  fixture.write(path, "\n".repeat(251));
  const result = fixture.run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /251 lines, before 250, limit 200/);
});

test("the general line limit applies even to excluded folders and test libraries", (context): void => {
  const fixture = sourceFixture(context);
  const paths = ["vendor/src/lib.rs", "generated/a.rs", "pkg/tests/fixture/src/lib.rs", "main.rs"];
  for (const path of paths) fixture.write(path, "\n".repeat(799));
  assertQuiet(fixture.run());
  for (const lines of [800, 1000, 1001]) {
    for (const path of paths) fixture.write(path, "\r\n".repeat(lines - 1) + "tail");
    const result = fixture.run();
    assert.equal(result.status, lines > 1000 ? 1 : 0, result.stderr);
    for (const path of paths) {
      const prefix = lines > 1000 ? "error" : "warning";
      assert.ok(result.stderr.includes(`${prefix}: ${path} has ${lines} lines,`), result.stderr);
    }
  }
});

test("Host production lines include new subfolders and exclude tests and test support", (context): void => {
  const fixture = sourceFixture(context);
  const path = `${host}/wiring.rs`;
  fixture.write(path, "one\ntwo");
  fixture.commit();
  for (const file of ["wiring_test.rs", "tests/helper.rs", "wiring_test_support.rs"])
    fixture.write(`${host}/${file}`);
  assertQuiet(fixture.run());
  fixture.write(path, "one\ntwo\nthree");
  const addedLine = fixture.run();
  assert.equal(addedLine.status, 1);
  assert.match(addedLine.stderr, /The Host has 3 lines, before 2, limit 0/);
  fixture.write(path, "one");
  assertQuiet(fixture.run());
  fixture.write(`${host}/new_sub/extra.rs`, "three\nfour");
  const addedFile = fixture.run();
  assert.equal(addedFile.status, 1);
  assert.match(addedFile.stderr, /The Host has 3 lines, before 2, limit 0/);
});

test("the default compares with the merge base when origin/main has moved ahead", (context): void => {
  const fixture = sourceFixture(context);
  fixture.populate(src, 10);
  const fork = fixture.commit();
  unlinkSync(join(fixture.root, src, "file_10.rs"));
  fixture.git("update-ref", "refs/remotes/origin/main", fixture.commit());
  fixture.git("switch", "--quiet", "--detach", fork);
  assertQuiet(fixture.run([]));
  const main = fixture.run(["origin/main"]);
  assert.equal(main.status, 1);
  assert.match(main.stderr, /10 files, before 9/);
});

test("only a valid empty Git comparison passes without any measured sources", (context): void => {
  const fixture = sourceFixture(context);
  const empty = fixture.run();
  assertQuiet(empty);
  assert.equal(empty.stdout, "Source sizes are fine (0 checked).\n");
  for (const args of [["--unknown"], ["-x"], ["HEAD", "HEAD"]]) {
    const result = fixture.run(args);
    assert.equal(result.status, 2);
    assert.match(
      result.stderr,
      /Usage: node verification\/tooling\/check-source-sizes.ts \[base-rev\]/,
    );
  }
  for (const args of [[], ["no-such-ref"], ["HEAD^{tree}"], [""]])
    assert.equal(fixture.run(args).status, 2);
  const outside = mkdtempSync(join(tmpdir(), "outside-git-"));
  context.after(() => rmSync(outside, { recursive: true, force: true }));
  assert.equal(fixture.run(["HEAD"], outside).status, 2);
});

test("the background CI step fetches the event base instead of comparing with the local merge base", (context): void => {
  const workflow = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const step = workflow.split("\n      - ").find((part) => part.includes("id: rust_file_size\n"));
  assert.ok(step?.includes("background: true"));
  const script = step?.split("\n        run: |\n")[1];
  assert.ok(script);

  const origin = sourceFixture(context);
  origin.populate(src, 9);
  const base = origin.commit();
  const checkout = sourceFixture(context);
  checkout.populate(src, 10);
  checkout.git("update-ref", "refs/remotes/origin/main", checkout.commit());
  checkout.git("remote", "add", "origin", origin.root);
  symlinkSync(
    fileURLToPath(new URL("../", import.meta.url)),
    join(checkout.root, "verification"),
    "dir",
  );
  const runStep = (sha: string): SpawnSyncReturns<string> =>
    spawnSync("bash", ["-ec", script], {
      cwd: checkout.root,
      encoding: "utf8",
      env: {
        ...process.env,
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_CONFIG_NOSYSTEM: "1",
        BASE_SHA: sha,
      },
    });

  assertQuiet(runStep(""));
  const result = runStep(base);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /10 files, before 9, limit 8/);
  assert.equal(checkout.git("rev-parse", "FETCH_HEAD"), base);
});

test("empty modules count, ignored tracked files stay covered and literal paths retain line counts", (context): void => {
  const fixture = sourceFixture(context);
  fixture.populate(src, 8);
  fixture.write("tracked.rs");
  const base = fixture.commit();
  fixture.write(".gitignore", "tracked.rs\nignored.rs\n");
  fixture.write("tracked.rs", "\n".repeat(1001));
  fixture.write("ignored.rs", "\n".repeat(1001));
  fixture.write(`${src}/empty.rs`, "");
  fixture.write(
    "space: café.rs",
    Buffer.from(Array.from({ length: 1001 }, () => [255, 10]).flat()),
  );
  fixture.write("line\nbreak.rs", "\n".repeat(1001));
  fixture.write("unicode.rs", "text\u2028text\u2029".repeat(1001));

  const result = fixture.run([base]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /9 files, before 8/);
  assert.match(result.stderr, /tracked\.rs has 1001 lines, before 1/);
  assert.ok(result.stderr.includes("space: café.rs has 1001 lines"));
  assert.ok(result.stderr.includes("line\nbreak.rs has 1001 lines"));
  assert.doesNotMatch(result.stderr, /ignored\.rs|unicode\.rs/);
  fixture.commit();
  assertQuiet(fixture.run());
});
