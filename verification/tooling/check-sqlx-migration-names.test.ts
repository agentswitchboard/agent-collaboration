import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { validateAddedSqlxMigrations } from "./check-sqlx-migration-names.ts";

const dir = "crates/store/migrations/native";
const legacy = ["0044_previous.sql", "202612260001_legacy.sql"];
const current = "20261228000000_latest.sql";
const valid = "20261229153000_add_foo.sql";
const invalid = [
  "0045_foo.sql",
  "202612290001_foo.sql",
  "20260230120000_bad_date.sql",
  "20261229250000_bad_hour.sql",
  "20261228000000_collision.sql",
  "20261229153000_UpperCase.sql",
  "20261227000000_older.sql",
];

test("numeric order, UTC calendar, slug and duplicates apply per migration directory", () => {
  const validate = (names: string[], existing: string[] = []) =>
    validateAddedSqlxMigrations({
      addedPaths: names.map((name) => dir + "/" + name),
      existingFilesByDir: new Map([[dir, existing]]),
    });
  assert.deepEqual(validate([], legacy), []);
  assert.deepEqual(validate([valid], legacy), []);
  assert.deepEqual(validate([valid], [current]), []);
  assert.deepEqual(validate(["20280229235959_leap.sql"]), []);
  for (const name of [
    ...invalid,
    "20251231235959_old.sql",
    "20261229156000_minutes.sql",
    "20261229153060_seconds.sql",
    "20261229153000_bad__slug.sql",
  ]) {
    const errors = validate(
      [name],
      name.includes("collision") || name.includes("older") ? [current] : [],
    );
    assert.equal(errors.length, 1, name);
    assert.ok(errors[0]?.includes(name));
  }
  assert.equal(validate([valid, "20261229153000_again.sql"]).length, 1);
  assert.deepEqual(
    validateAddedSqlxMigrations({
      addedPaths: [
        dir + "/" + valid,
        "crates/other/migrations/" + valid,
        dir + "/tests/fixtures/0045_test.sql",
        "tests/fixtures/invalid.sql",
      ],
      existingFilesByDir: new Map(),
    }),
    [],
  );
});

test("real Git ranges check only new names against the base tree", (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "sqlx-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const git = (...args: string[]) =>
    execFileSync(
      "git",
      [
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "-c",
        "core.hooksPath=/dev/null",
        ...args,
      ],
      { cwd, encoding: "utf8" },
    );
  const cli = fileURLToPath(new URL("./check-sqlx-migration-names.ts", import.meta.url));
  const check = (event: string, ...args: string[]) =>
    spawnSync(process.execPath, [cli, ...args], {
      cwd,
      encoding: "utf8",
      env: { ...process.env, CI_EVENT_NAME: event, CI_DIFF_BASE: "HEAD~1", CI_DIFF_HEAD: "HEAD" },
    });
  const commit = (...names: string[]) => {
    for (const name of names) writeFileSync(join(cwd, dir, name), "SELECT 1;");
    git("add", ".");
    git("commit", "-qm", "fixture");
  };
  git("init", "-q");
  mkdirSync(join(cwd, dir), { recursive: true });
  commit(...legacy, current);
  assert.equal(check("push").status, 0);
  writeFileSync(join(cwd, dir, current), "SELECT 2;");
  commit();
  assert.equal(check("pull_request").status, 0);
  commit(valid);
  assert.equal(check("", "--base", "HEAD~1", "--head", "HEAD").status, 0);
  assert.equal(check("merge_group").status, 0);
  commit(...invalid, "20261230153000_a.sql", "20261230153000_b.sql");
  for (const event of ["push", "merge_group", "pull_request"]) {
    const result = check(event);
    assert.equal(result.status, 1, result.stderr);
    for (const name of invalid) assert.ok(result.stderr.includes(dir + "/" + name), name);
    assert.match(result.stderr, /Duplicate migration version/);
    assert.match(result.stderr, /YYYYMMDDHHMMSS_<snake_case_slug>.sql/);
  }
  assert.equal(check("", "--base", "HEAD").status, 2);
  assert.equal(check("", "--base", "missing", "--head", "HEAD").status, 2);
});
