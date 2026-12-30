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
import { evaluateFolderFileCounts, folderFileCountConfig } from "./check-folder-file-count.ts";

const checker = fileURLToPath(new URL("./check-folder-file-count.ts", import.meta.url));
const baselinePath = "architecture/folder-file-count-baseline.json";
const srcRoot = "crates/example/src";
const nested = "crates/example/src/transport/http";
const integration = "crates/example/tests/integration";
const blessCommand = "node verification/tooling/check-folder-file-count.ts --bless";
const limits = { excludeUnitTestSiblings: true, maxSrcRootFiles: 8, maxSubfolderFiles: 16 };
const compareHead = ["--base-ref", "HEAD"];

interface FolderFixture {
  readonly root: string;
  readonly commit: () => void;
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
    commit(): void {
      execFileSync("git", ["add", "--all"], { cwd: root, env });
      execFileSync(
        "git",
        [
          "-c",
          "user.name=Fixture",
          "-c",
          "user.email=fixture@example.invalid",
          "commit",
          "--quiet",
          "--no-gpg-sign",
          "-m",
          "Record fixture baseline",
        ],
        { cwd: root, env },
      );
    },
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

test("exact baseline counts warn and growth fails without changing the baseline", (context): void => {
  const fixture = folderFixture(context);
  const baseline = JSON.stringify({ folders: { [srcRoot]: 10 } });
  fixture.write(baselinePath, baseline);
  fixture.populate(srcRoot, 10);
  const unchanged = fixture.run();
  assert.equal(unchanged.status, 0, unchanged.stderr);
  assert.match(
    unchanged.stderr,
    /Folder file count warning: "crates\/example\/src".*10 files.*limit 8.*baseline 10.*request_\* \(10\)/,
  );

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

test("compliant folders require removal of stale entries even with lower counts", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 8);
  fixture.populate(nested, 15);
  fixture.write(baselinePath, JSON.stringify({ folders: { [srcRoot]: 7, [nested]: 14 } }));

  const checked = fixture.run();
  assert.equal(checked.status, 1, checked.stderr);
  assert.match(checked.stderr, /no longer over the limit \(baseline 7, now 8\)/);
  assert.match(checked.stderr, /no longer over the limit \(baseline 14, now 15\)/);
  assert.ok(checked.stderr.includes(blessCommand));
  const blessed = fixture.run(["--bless"]);
  assert.equal(blessed.status, 0, blessed.stderr);
  const updated = readFileSync(join(fixture.root, baselinePath), "utf8");
  assert.deepEqual(JSON.parse(updated).folders, {});
});

for (const count of [9, 8, 0]) {
  test(`a shrink from 10 to ${count} must be recorded before the check passes`, (context): void => {
    const fixture = folderFixture(context);
    const baseline = JSON.stringify({ limits, folders: { [srcRoot]: 10 } });
    fixture.write(baselinePath, baseline);
    fixture.populate(srcRoot, count);

    const checked = fixture.run();
    assert.equal(checked.status, 1, checked.stderr);
    assert.ok(checked.stderr.includes(`"${srcRoot}"`));
    assert.ok(checked.stderr.includes(blessCommand));
    if (count === 9) assert.match(checked.stderr, /shrank from baseline 10 to 9 \(limit 8\)/);
    else assert.ok(checked.stderr.includes(`no longer over the limit (baseline 10, now ${count})`));
    assert.equal(readFileSync(join(fixture.root, baselinePath), "utf8"), baseline);

    const blessed = fixture.run(["--bless"]);
    assert.equal(blessed.status, 0, blessed.stderr);
    assert.deepEqual(JSON.parse(readFileSync(join(fixture.root, baselinePath), "utf8")), {
      limits,
      folders: count === 9 ? { [srcRoot]: 9 } : {},
    });
    assert.equal(fixture.run().status, 0);
    fixture.populate(srcRoot, 10);
    assert.equal(fixture.run().status, 1);
  });
}

test("unstaged tracked deletions count immediately and a lower baseline passes against HEAD", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 10);
  fixture.write(baselinePath, JSON.stringify({ limits, folders: { [srcRoot]: 10 } }));
  fixture.commit();
  unlinkSync(join(fixture.root, srcRoot, "request_10.rs"));

  const result = fixture.run();
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /shrank from baseline 10 to 9/);
  const blessed = fixture.run([...compareHead, "--bless"]);
  assert.equal(blessed.status, 0, blessed.stderr);
  const checked = fixture.run(compareHead);
  assert.equal(checked.status, 0, checked.stderr);
  assert.match(checked.stderr, /9 files.*baseline 9/);
});

test("bless initializes, shrinks, drops compliant and deleted folders, then refuses new violations", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 10);
  fixture.populate(nested, 17);
  fixture.populate(integration, 18);
  fixture.populate("other/src", 8);
  const absolute = join(fixture.root, "custom/baseline.json");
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

test("the base commit rejects manual increases and additions even when live counts agree", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 9);
  fixture.write(baselinePath, JSON.stringify({ limits, folders: { [srcRoot]: 9 } }));
  fixture.commit();
  fixture.populate(srcRoot, 10);
  fixture.populate(nested, 17);
  const raised = JSON.stringify({ limits, folders: { [srcRoot]: 10, [nested]: 17 } });
  fixture.write(baselinePath, raised);

  for (const args of [compareHead, [...compareHead, "--bless"]]) {
    const result = fixture.run(args);
    assert.equal(result.status, 1, result.stderr);
    assert.match(
      result.stderr,
      /"crates\/example\/src" raised its baseline from 9 to 10 compared to HEAD/,
    );
    assert.ok(
      result.stderr.includes(`"${nested}" was added to the baseline (17) compared to HEAD`),
    );
    assert.equal(readFileSync(join(fixture.root, baselinePath), "utf8"), raised);
  }
});

test("a committed baseline cannot be deleted or replaced by reinitializing after growth", (context): void => {
  const fixture = folderFixture(context);
  fixture.write(baselinePath, JSON.stringify({ limits, folders: {} }));
  fixture.commit();
  const path = join(fixture.root, baselinePath);
  unlinkSync(path);
  const deleted = fixture.run(compareHead);
  assert.equal(deleted.status, 1, deleted.stderr);
  assert.match(deleted.stderr, /deleted compared to HEAD/);

  fixture.populate(srcRoot, 9);
  const refused = fixture.run([...compareHead, "--bless"]);
  assert.equal(refused.status, 1, refused.stderr);
  assert.match(refused.stderr, /added to the baseline \(9\)/);
  assert.throws(() => readFileSync(path), { code: "ENOENT" });
  assert.equal(fixture.run(["--bless"]).status, 0);
  const replaced = fixture.run(compareHead);
  assert.equal(replaced.status, 1, replaced.stderr);
  assert.match(replaced.stderr, /added to the baseline \(9\)/);
});

test("candidate and proposed limits cannot relax or omit the base limits", (context): void => {
  const fixture = folderFixture(context);
  const stricter = { ...limits, maxSrcRootFiles: 7, maxSubfolderFiles: 15 };
  const original = JSON.stringify({ limits: stricter, folders: {} });
  fixture.write(baselinePath, original);
  fixture.commit();

  for (const candidate of [
    undefined,
    { ...stricter, maxSrcRootFiles: 8 },
    { ...stricter, maxSubfolderFiles: 16 },
  ]) {
    fixture.write(baselinePath, JSON.stringify({ limits: candidate, folders: {} }));
    const checked = fixture.run(compareHead);
    assert.equal(checked.status, 1, checked.stderr);
    assert.match(checked.stderr, /baseline error: .*limit/i);
  }
  fixture.write(baselinePath, original);
  const proposed = fixture.run([...compareHead, "--bless"]);
  assert.equal(proposed.status, 1, proposed.stderr);
  assert.equal(readFileSync(join(fixture.root, baselinePath), "utf8"), original);
});

test("only a valid commit without the baseline allows the first introduction", (context): void => {
  const fixture = folderFixture(context);
  fixture.populate(srcRoot, 9);
  fixture.commit();
  const args = [...compareHead, "--baseline", join(fixture.root, baselinePath)];
  const initial = fixture.run([...args, "--bless"]);
  assert.equal(initial.status, 0, initial.stderr);
  assert.equal(fixture.run(args).status, 0);

  const missing = fixture.run(["--base-ref", "unknown-revision"]);
  assert.equal(missing.status, 2);
  assert.match(missing.stderr, /unknown-revision/);
  const outside = fixture.run([...compareHead, "--baseline", "../outside.json"]);
  assert.equal(outside.status, 2);
  assert.match(outside.stderr, /outside|escape/);
});

test("a malformed base at a custom path fails closed even with a valid replacement", (context): void => {
  const fixture = folderFixture(context);
  const path = "other counts/custom.json";
  fixture.write(path, "{");
  fixture.commit();
  fixture.write(path, '{"folders":{}}');
  const result = fixture.run(
    ["--baseline", path, ...compareHead, "--bless"],
    join(fixture.root, "other counts"),
  );
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /HEAD:other counts\/custom.json/);
  assert.equal(readFileSync(join(fixture.root, path), "utf8"), '{"folders":{}}');
});

test("the CI step fetches an absent base and rejects an increase that passes without a base", (context): void => {
  const workflow = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const step = workflow.split("\n      - ").find((part) => part.includes("id: rust_file_size\n"));
  assert.ok(step);
  assert.match(
    step,
    /FOLDER_LIMIT_BASE_SHA: .*github\.event\.pull_request\.base\.sha \|\| github\.event\.merge_group\.base_sha/,
  );
  const script = step.split("\n        run: |\n")[1];
  assert.ok(script);

  const origin = folderFixture(context);
  origin.write(baselinePath, JSON.stringify({ limits, folders: { [srcRoot]: 9 } }));
  origin.commit();
  const base = execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: origin.root,
    encoding: "utf8",
  }).trim();
  const checkout = folderFixture(context);
  checkout.populate(srcRoot, 10);
  checkout.write(baselinePath, JSON.stringify({ limits, folders: { [srcRoot]: 10 } }));
  execFileSync("git", ["remote", "add", "origin", origin.root], { cwd: checkout.root });
  symlinkSync(
    fileURLToPath(new URL("../", import.meta.url)),
    join(checkout.root, "verification"),
    "dir",
  );

  const runStep = (sha: string): SpawnSyncReturns<string> => {
    return spawnSync("bash", ["-ec", script], {
      cwd: checkout.root,
      encoding: "utf8",
      env: {
        ...process.env,
        GIT_CONFIG_GLOBAL: "/dev/null",
        GIT_CONFIG_NOSYSTEM: "1",
        ARCHITECTURE_BLESS: "",
        FOLDER_LIMIT_BASE_SHA: sha,
      },
    });
  };

  const push = runStep("");
  assert.equal(push.status, 0, push.stderr);
  assert.match(push.stdout, /Folder file count check passed/);
  const pullRequest = runStep(base);
  assert.equal(pullRequest.status, 1, pullRequest.stderr);
  assert.ok(
    pullRequest.stderr.includes(`raised its baseline from 9 to 10 compared to ${base}`),
    pullRequest.stderr,
  );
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
  for (const args of [
    ["--unknown"],
    ["--baseline"],
    ["--baseline", "--bless"],
    ["--base-ref"],
    ["--base-ref", "-x"],
  ]) {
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
