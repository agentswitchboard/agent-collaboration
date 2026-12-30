import assert from "node:assert/strict";
import { execFileSync, spawnSync, type SpawnSyncReturns } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import { evaluateFolderFileCounts, folderFileCountConfig } from "./check-folder-file-count.ts";

const checker = fileURLToPath(new URL("./check-folder-file-count.ts", import.meta.url));
const baselinePath = "architecture/folder-file-count-baseline.json";
const srcRoot = "crates/example/src";
const nested = "crates/example/src/transport/http";
const integration = "crates/example/tests/integration";

interface FolderFixture {
  readonly root: string;
  readonly write: (path: string, contents?: string) => void;
  readonly populate: (folder: string, count: number, suffix?: string) => void;
  readonly run: (args?: string[], cwd?: string, bless?: boolean) => SpawnSyncReturns<string>;
}

function folderFixture(context: TestContext): FolderFixture {
  const root = mkdtempSync(join(tmpdir(), "folder-count-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  const env = { ...process.env, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null" };
  execFileSync("git", ["init", "--quiet"], { cwd: root, env });

  function write(path: string, contents = ""): void {
    const file = join(root, path);
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, contents);
  }

  return {
    root,
    write,
    populate(folder, count, suffix = ".rs"): void {
      for (let index = 1; index <= count; index++) write(`${folder}/request_${index}${suffix}`);
    },
    run(args = [], cwd = root, bless = false): SpawnSyncReturns<string> {
      return spawnSync(process.execPath, [checker, ...args], {
        cwd,
        encoding: "utf8",
        env: { ...env, ARCHITECTURE_BLESS: bless ? "1" : "" },
      });
    },
  };
}

test("the exact limits apply independently to each Git folder", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 8);
  fixture.populate(srcRoot, 8, "_test.rs");
  fixture.populate(nested, 16);
  fixture.populate(integration, 16, "_test.rs");
  fixture.write(`${srcRoot}/notes.ts`);
  fixture.write(".gitignore", "ignored.rs\n");
  fixture.write(`${srcRoot}/ignored.rs`);

  const result = fixture.run();
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  assert.match(result.stdout, /3 folders/);
});

test("a ninth src file fails from a subdirectory and suggests the top three shared prefixes", (context): void => {
  const fixture = folderFixture(context);
  fixture.write(`${srcRoot}/get_one.rs`);
  execFileSync("git", ["add", "--", srcRoot], { cwd: fixture.root });
  fixture.write(".gitignore", "get_one.rs\n");
  for (const name of ["Get-two", "getThree", "auth_a", "auth_b", "readA", "readB", "z_a", "z_b"])
    fixture.write(`${srcRoot}/${name}.rs`);

  const result = fixture.run([], join(fixture.root, srcRoot));
  assert.equal(result.status, 1, result.stderr);
  assert.match(
    result.stderr,
    /Folder file count error: "crates\/example\/src".*src.*9 files.*limit 8/,
  );
  assert.match(result.stderr, /get_\* \(3\), auth_\* \(2\), read_\* \(2\)/);
  assert.doesNotMatch(result.stderr, /z_\*/);
  assert.match(result.stderr, /split.*subfolders/i);
});

test("17 files fail under src and tests, including test names anywhere under tests", (context): void => {
  const fixture = folderFixture(context);
  const folders = [nested, integration, `${srcRoot}/tests`, "tests", "tests/nested/src"];
  for (const folder of folders)
    fixture.populate(folder, 17, folder === nested ? ".rs" : "_test.rs");

  const result = fixture.run();
  assert.equal(result.status, 1, result.stderr);
  for (const folder of folders) {
    const line = result.stderr.split("\n").find((message) => message.includes(`"${folder}"`));
    assert.match(line ?? "", /subfolder.*17 files.*limit 16.*request_\* \(17\)/);
  }
});

test("disabling sibling exclusion counts four unit tests alongside five modules", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 5);
  fixture.populate(srcRoot, 4, "_test.rs");
  const paths = execFileSync("git", ["ls-files", "--others", "-z"], {
    cwd: fixture.root,
    encoding: "utf8",
  });

  const result = evaluateFolderFileCounts(
    paths.split("\0"),
    {},
    {
      ...folderFileCountConfig,
      excludeUnitTestSiblings: false,
    },
  );
  assert.equal(result.errors.length, 1);
  assert.match(result.errors[0] ?? "", /9 files.*limit 8/);
});

test("listed folders warn above the limit and growth fails without changing the baseline", (context): void => {
  const fixture = folderFixture(context);
  const baseline = JSON.stringify({ folders: { [srcRoot]: 10 } });
  fixture.write(baselinePath, baseline);
  for (const count of [9, 10]) {
    fixture.populate(srcRoot, count);
    const result = fixture.run();
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stderr, /Folder file count warning: "crates\/example\/src"/);
    assert.ok(result.stderr.includes(`${count} files`));
    assert.match(result.stderr, /limit 8.*baseline 10/);
    assert.ok(result.stderr.includes(`request_* (${count})`));
  }

  fixture.populate(srcRoot, 11);
  for (const args of [[], ["--bless"]]) {
    const result = fixture.run(args);
    assert.equal(result.status, 1, result.stderr);
    assert.match(
      result.stderr,
      /error: "crates\/example\/src".*11 files.*limit 8.*baseline 10.*request_\* \(11\)/,
    );
    assert.match(result.stderr, /do not raise the baseline/i);
    assert.equal(readFileSync(join(fixture.root, baselinePath), "utf8"), baseline);
  }
});

test("compliant folders ignore stale lower counts and bless removes those entries", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 8);
  fixture.populate(nested, 15);
  fixture.write(baselinePath, JSON.stringify({ folders: { [srcRoot]: 7, [nested]: 14 } }));

  const checked = fixture.run();
  assert.equal(checked.status, 0, checked.stderr);
  assert.equal(checked.stderr, "");
  const blessed = fixture.run(["--bless"]);
  assert.equal(blessed.status, 0, blessed.stderr);
  const updated = readFileSync(join(fixture.root, baselinePath), "utf8");
  assert.deepEqual(JSON.parse(updated).folders, {});
});

test("bless initializes, shrinks, drops compliant and deleted folders, then refuses new violations", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 10);
  fixture.populate(nested, 17);
  fixture.populate(integration, 18);
  fixture.populate("other/src", 8);
  const absolute = join(fixture.root, "custom/baseline.json");
  const limits = { excludeUnitTestSiblings: true, maxSrcRootFiles: 8, maxSubfolderFiles: 16 };
  const initial = fixture.run(
    ["--baseline", "custom/baseline.json", "--bless"],
    join(fixture.root, nested),
  );
  assert.equal(initial.status, 0, initial.stderr);
  const contents = readFileSync(absolute, "utf8");
  assert.deepEqual(JSON.parse(contents), {
    limits,
    folders: { [srcRoot]: 10, [nested]: 17, [integration]: 18 },
  });
  assert.ok(contents.indexOf(`"${srcRoot}"`) < contents.indexOf(`"${nested}"`));
  assert.ok(contents.indexOf(`"${nested}"`) < contents.indexOf(`"${integration}"`));

  unlinkSync(join(fixture.root, srcRoot, "request_10.rs"));
  unlinkSync(join(fixture.root, nested, "request_17.rs"));
  rmSync(join(fixture.root, integration), { recursive: true });
  const args = ["--baseline", absolute];
  const shrunk = fixture.run(args, fixture.root, true);
  assert.equal(shrunk.status, 0, shrunk.stderr);
  const updated = readFileSync(absolute, "utf8");
  assert.deepEqual(JSON.parse(updated), { limits, folders: { [srcRoot]: 9 } });

  fixture.populate(nested, 17);
  const refused = fixture.run(args, fixture.root, true);
  assert.equal(refused.status, 1, refused.stderr);
  assert.ok(refused.stderr.includes(nested));
  assert.equal(readFileSync(absolute, "utf8"), updated);
});

test("only source folders outside excluded trees contribute", (context): void => {
  const fixture = folderFixture(context);
  for (const folder of [
    "docs/src",
    "tmp/src",
    ".agents/src",
    ".claude/src",
    "review/test-fixtures/src",
    "crates/a/examples",
    "crates/a",
    "vendor/example/src",
    "src/generated",
    "src/__generated__",
    "src/vendors",
    "src/target",
    "src/node_modules",
    "src/dist",
    "src/build",
    "src/test-fixtures",
  ])
    fixture.populate(folder, 17);

  const result = fixture.run();
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  assert.match(result.stdout, /0 folders/);
});

test("malformed baselines fail closed even when blessing", (context): void => {
  const fixture = folderFixture(context);
  for (const invalid of [
    "{",
    "[]",
    "{}",
    '{"folders":[]}',
    '{"folders":{"":9}}',
    '{"folders":{"src":0}}',
    '{"folders":{"src":1.5}}',
    '{"folders":{"src":9007199254740992}}',
  ]) {
    fixture.write(baselinePath, invalid);
    const result = fixture.run(["--bless"]);
    assert.equal(result.status, 2, result.stderr);
    assert.match(result.stderr, /baseline/i);
    assert.equal(readFileSync(join(fixture.root, baselinePath), "utf8"), invalid);
  }
});

test("bad options and invocation outside Git cannot pass as an empty tree", (context): void => {
  const fixture = folderFixture(context);
  for (const args of [["--unknown"], ["--baseline"], ["--baseline", "--bless"]]) {
    const result = fixture.run(args);
    assert.equal(result.status, 2);
    assert.match(result.stderr, /Usage:/);
  }
  const outside = mkdtempSync(join(tmpdir(), "outside-git-"));
  context.after(() => rmSync(outside, { recursive: true, force: true }));
  const result = fixture.run([], outside);
  assert.equal(result.status, 2);
  assert.match(result.stderr, /cannot discover Git repository/);
});
