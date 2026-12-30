import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test, type TestContext } from "node:test";

const script = join(import.meta.dirname, "set-release-version.ts");
const schema = "crates/collaboration-mcp/src/mcp_server/snapshots/provider_observation.schema.json";
const manifest = `[workspace]
members = ["app","lib","fixed"]
[workspace.package]
edition = "2024"
version = "1.0.0" # keep
[workspace.dependencies]
version = "1.0.0"
`;
const lock = `version = 4

[[package]]
name = "app"
version = "1.0.0"
dependencies = ["library"]

[[package]]
name = "library"
version = "1.0.0"

[[package]]
name = "app"
version = "0.9.0"
source = "registry+example"

[[package]]
name = "sqlx-durable-object"
version = "1.0.0"
`;
const snapshot = '{"value":"1.0.0", "x-router-version":"1.0.0","keep":[ 1,2 ]}\n';

function fixture(t: TestContext) {
  const root = mkdtempSync(join(tmpdir(), "version-bump-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  function write(path: string, content: string): void {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), content);
  }
  write("Cargo.toml", manifest);
  write("Cargo.lock", lock);
  write(schema, snapshot);
  write("app/Cargo.toml", '[package]\nname = "app"\nversion.workspace = true');
  write("lib/Cargo.toml", '[package]\nname = "library"\nversion = { workspace = true }');
  write("fixed/Cargo.toml", '[package]\nname = "sqlx-durable-object"\nversion = "1.0.0"');
  function contents(): string[] {
    return ["Cargo.toml", "Cargo.lock", schema].map((path) =>
      readFileSync(join(root, path), "utf8"),
    );
  }
  function run(status: number, ...args: string[]): string {
    const result = spawnSync(process.execPath, [script, "--repo", root, ...args], {
      encoding: "utf8",
    });
    assert.equal(result.status, status, result.stderr);
    return result.stderr;
  }
  return { root, write, contents, run };
}

test("read-only audit of the actual checkout", (): void => {
  const result = spawnSync(process.execPath, [script, "--check"], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /matches [1-9]\d* inheriting packages/u);
});

test("dry run transforms the real compact schema and leaves all release files unchanged", (): void => {
  const files = ["Cargo.toml", "Cargo.lock", schema].map((path) =>
    join(import.meta.dirname, "../..", path),
  );
  const before = files.map((path) => readFileSync(path));
  const result = spawnSync(process.execPath, [script, "99.0.0", "--dry-run", "--skip-tag-check"], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Dry run: .* -> 99\.0\.0/u);
  assert.deepEqual(
    files.map((path) => readFileSync(path)),
    before,
  );
});

test("release replacements preserve permissions and leave hard-linked originals intact", (t): void => {
  const { root, run } = fixture(t);
  const files = ["Cargo.toml", "Cargo.lock", schema].map((path) => join(root, path));
  for (const path of files) {
    chmodSync(path, 0o640);
    linkSync(path, path + ".original");
  }
  run(0, "1.1.0", "--skip-tag-check");
  for (const path of files) assert.equal(statSync(path).mode & 0o777, 0o640);
  assert.deepEqual(
    files.map((path) => readFileSync(path + ".original", "utf8")),
    [manifest, lock, snapshot],
  );
  run(0, "--check");
});

test("failed schema staging preserves release bytes and removes both staged siblings", (t) => {
  const { root, run } = fixture(t);
  const directory = dirname(join(root, schema));
  const mode = statSync(directory).mode & 0o777;
  const restore = () => chmodSync(directory, mode);
  const readBytes = () =>
    ["Cargo.toml", "Cargo.lock", schema].map((path) => readFileSync(join(root, path)));
  const before = readBytes();
  t.after(() => {
    if (existsSync(directory)) restore();
  });
  try {
    chmodSync(directory, 0o500);
    assert.match(
      run(1, "1.1.0", "--skip-tag-check"),
      /EACCES.*\.provider_observation\.schema\.json\./u,
    );
  } finally {
    restore();
  }
  assert.deepEqual(readBytes(), before);
  assert.deepEqual(
    readdirSync(root).filter((name) => /^\.Cargo\.(?:toml|lock)\./u.test(name)),
    [],
  );
});

test("tagless checkout warns about remote monotonicity unless tag checks are skipped", (t): void => {
  const { root, run } = fixture(t);
  execFileSync("git", ["init", "--quiet", "-b", "main"], { cwd: root });
  assert.match(
    run(0, "1.1.0", "--dry-run"),
    /Warning: no local v<major>\.<minor>\.<patch> tags found.*git fetch --tags origin/u,
  );
  assert.equal(run(0, "1.1.0", "--dry-run", "--skip-tag-check"), "");
});

test("dry run and audit leave all bytes alone, a bump changes only the three version surfaces", (t): void => {
  const { run, contents } = fixture(t);
  run(0, "--check");
  run(0, "1.1.0", "--dry-run", "--skip-tag-check");
  assert.deepEqual(contents(), [manifest, lock, snapshot]);
  run(0, "1.1.0", "--skip-tag-check");
  assert.deepEqual(contents(), [
    manifest.replace("1.0.0", "1.1.0"),
    lock.replace("1.0.0", "1.1.0").replace("1.0.0", "1.1.0"),
    '{"value":"1.0.0", "x-router-version":"1.1.0","keep":[ 1,2 ]}\n',
  ]);
  run(0, "--check");
});

test("higher hotfix tag wins over main, non-release tags are ignored", (t): void => {
  const { root, run, contents } = fixture(t);
  function git(...args: string[]): void {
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
        "tag.gpgsign=false",
        ...args,
      ],
      { cwd: root },
    );
  }
  git("init", "--quiet", "-b", "main");
  git("commit", "--allow-empty", "-m", "base");
  git("switch", "--quiet", "-c", "patch");
  git("commit", "--allow-empty", "-m", "hotfix");
  for (const tag of ["v1.0.10", "v1.0.9", "v2.0.0-rc", "v02.0.0"]) git("tag", tag);
  git("switch", "--quiet", "main");
  for (const next of ["1.0.9", "1.0.10"]) assert.match(run(1, next), /greater than tag v1\.0\.10/u);
  assert.deepEqual(contents(), [manifest, lock, snapshot]);
  assert.equal(run(0, "1.0.11"), "");
  run(0, "--check");
});

test("invalid or non-increasing versions fail before writes", (t): void => {
  const { run, contents } = fixture(t);
  for (const next of ["1.0.0", "0.9.0", "1.0.01", "v1.0.1", "1.0.1-rc"]) {
    assert.match(run(1, next, "--skip-tag-check"), /strict/u);
    assert.deepEqual(contents(), [manifest, lock, snapshot]);
  }
});

for (const [reason, path, content, pattern] of [
  ["drifted local version", "Cargo.lock", lock.replace("1.0.0", "0.9.0"), /app is/u],
  [
    "missing local package",
    "Cargo.lock",
    lock.replace('name = "app"', 'name = "other"'),
    /Missing local/u,
  ],
  [
    "drifted schema",
    schema,
    snapshot.replace(':"1.0.0","keep"', ':"1.0.1","keep"'),
    /x-router-version/u,
  ],
  [
    "qualified dependency",
    "Cargo.lock",
    lock.replace('["library"]', '["library 1.0.0"]'),
    /version-qualified/u,
  ],
  ["noncompact schema", schema, snapshot.replace('version":', 'version": '), /exactly one/u],
  ["duplicate schema", schema, snapshot.replace('"value"', '"x-router-version"'), /exactly one/u],
] as const) {
  test(`a ${reason} prevents writing even the first file`, (t): void => {
    const { write, contents, run } = fixture(t);
    write(path, content);
    const before = contents();
    if (reason.startsWith("drifted") || reason.startsWith("missing"))
      assert.match(run(1, "--check"), pattern);
    assert.match(run(1, "1.1.0", "--skip-tag-check"), pattern);
    assert.deepEqual(contents(), before);
  });
}
