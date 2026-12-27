import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  statSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { z } from "zod";
import {
  centralCrates,
  lockBumpOnly,
  parsePrBody,
  routerRoute,
  signInPackages,
  switchboardRoute,
  touchesRouter,
  workspaceBump,
} from "./journey-routing.ts";
import { readJson, releaseChangesReportSchema } from "./release-schemas.ts";
import { readCommand } from "./git-history-reader.ts";
import { inventory } from "./release-changes.ts";

const root = resolve(import.meta.dirname, "../..");
const companion = resolve(root, "../switchboard-public");
test("every tracked Router path has an explicit classification", () => {
  const paths = readCommand(root, "git", ["ls-files", "-z"]).split("\0").filter(Boolean);
  assert.ok(paths.length > 0);
  assert.deepEqual(
    paths.filter((path) => routerRoute(path).kind === "unknown"),
    [],
  );
});

function cargoMetadata(args: string[]): unknown {
  return JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--locked", ...args], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 128 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    }),
  );
}
test("both Central hosts and every normal transitive workspace dependency require parity", () => {
  const workspace = z
    .object({
      packages: z.array(z.object({ name: z.string(), id: z.string(), manifest_path: z.string() })),
    })
    .parse(cargoMetadata(["--no-deps"]));
  const dependency = z.object({
    pkg: z.string(),
    dep_kinds: z.array(z.object({ kind: z.string().nullable() })),
  });
  const { resolve: graph } = z
    .object({
      resolve: z.object({
        nodes: z.array(z.object({ id: z.string(), deps: z.array(dependency) })),
      }),
    })
    .parse(cargoMetadata([]));
  const nodes = new Map(graph.nodes.map((node) => [node.id, node.deps]));
  const members = new Map(
    workspace.packages.map((pkg) => [pkg.id, basename(dirname(pkg.manifest_path))]),
  );
  const seen = new Set(
    workspace.packages
      .filter((pkg) =>
        ["collaboration-central-cloudflare", "collaboration-central-tokio"].includes(pkg.name),
      )
      .map((pkg) => pkg.id),
  );
  assert.equal(seen.size, 2);
  for (const id of seen) {
    const deps = nodes.get(id);
    assert.ok(deps, id);
    for (const dep of deps)
      if (members.has(dep.pkg) && dep.dep_kinds.some((edge) => edge.kind === null))
        seen.add(dep.pkg);
  }
  assert.ok(seen.size > 2);
  for (const id of seen) {
    const directory = members.get(id);
    assert.ok(directory && centralCrates.has(directory), id);
    assert.ok(routerRoute("crates/" + directory + "/src/lib.rs").parity, directory);
  }
});

const manifest = z.object({
  name: z.string(),
  dependencies: z.record(z.string(), z.string()).optional(),
});
function packageClosure(dir: string): Set<string> {
  const packages = new Map<string, z.infer<typeof manifest>>();
  for (const folder of readdirSync(dir)) {
    const file = join(dir, folder, "package.json");
    if (existsSync(file)) packages.set(folder, readJson(file, manifest));
  }
  const names = new Map([...packages].map(([folder, pkg]) => [pkg.name, folder]));
  const seen = new Set(["sign-in-host-node", "sign-in-host-cloudflare", "tool-host-node"]);
  for (const folder of seen) {
    const pkg = packages.get(folder);
    assert.ok(pkg, folder);
    for (const [name, spec] of Object.entries(pkg.dependencies ?? {})) {
      const child = names.get(name);
      if (spec.startsWith("workspace:")) assert.ok(child, name);
      if (child) seen.add(child);
    }
  }
  return seen;
}
test("package closure includes indirect workspace edges and terminates on cycles", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "release-manifests-"));
  t.after(() => rmSync(dir, { recursive: true }));
  for (const name of [
    "sign-in-host-node",
    "sign-in-host-cloudflare",
    "tool-host-node",
    "middle",
    "leaf",
  ]) {
    mkdirSync(join(dir, name));
    const child = name === "middle" ? "leaf" : "middle";
    writeFileSync(
      join(dir, name, "package.json"),
      JSON.stringify({ name, dependencies: { [child]: "workspace:*" } }),
    );
  }
  assert.deepEqual([...packageClosure(dir)].sort(), [
    "leaf",
    "middle",
    "sign-in-host-cloudflare",
    "sign-in-host-node",
    "tool-host-node",
  ]);
});
test(
  "the companion workspace closure and root configuration are covered",
  { skip: !existsSync(companion) },
  () => {
    const closure = packageClosure(join(companion, "packages"));
    assert.ok(closure.size > 3);
    for (const folder of closure) {
      assert.ok(signInPackages.has(folder), folder);
      assert.ok(switchboardRoute("packages/" + folder + "/src/main.ts").parity, folder);
    }
    for (const path of readCommand(companion, "git", ["ls-tree", "--name-only", "HEAD"])
      .trim()
      .split("\n")) {
      if (path !== "packages") {
        const rootPath = statSync(join(companion, path)).isDirectory() ? path + "/" : path;
        assert.notEqual(switchboardRoute(rootPath).kind, "unknown", path);
      }
    }
  },
);
test("product guidance takes precedence and paths take the union of matching rules", () => {
  assert.deepEqual(routerRoute("agent-skills/demo/readme.md").features, ["tools"]);
  assert.equal(routerRoute("README.md").kind, "nonProduct");
  assert.deepEqual(
    new Set(routerRoute("crates/fleet-wakes/src/board.rs").features),
    new Set(["time", "board", "tools"]),
  );
  for (const path of ["crates/new/src/lib.rs", "agent-skills/new/code.ts", "scripts/unknown.sh"]) {
    assert.equal(routerRoute(path).features.length, 6);
    assert.ok(routerRoute(path).parity);
  }
  assert.ok(routerRoute("crates/agent-automation/src/lib.rs").parity);
  assert.ok(routerRoute("crates/example/migrations/example.sql").parity);
});
test("workspace-only version pins exclude registry versions, features and checksums", () => {
  const toml =
    '[workspace.package]\nversion="1.2.3"\n[workspace.dependencies]\nlocal={path="crates/local",version="1.2.3"}\nexternal="3.0.0"';
  const updated = toml.replaceAll("1.2.3", "1.2.4");
  const versions = workspaceBump(toml, updated);
  assert.ok(versions);
  assert.equal(workspaceBump(toml, updated.replace("3.0.0", "3.0.1")), undefined);
  assert.equal(workspaceBump(toml, updated + "\n[features]\nfoo=[]"), undefined);
  const lock =
    '[[package]]\nname="local"\nversion="1.2.3"\n[[package]]\nname="external"\nversion="1.2.3"\nsource="registry"';
  assert.ok(lockBumpOnly(lock, lock.replace("1.2.3", "1.2.4"), versions));
  assert.ok(!lockBumpOnly(lock, lock.replaceAll("1.2.3", "1.2.4"), versions));
  for (const path of ["Cargo.toml", "Cargo.lock"]) {
    assert.equal(routerRoute(path, true).kind, "versionBumpOnly");
    assert.equal(routerRoute(path).features.length, 6);
    assert.ok(routerRoute(path).parity);
  }
});
test("website feature matrix, coupled links and conservative fallback", () => {
  const core = "packages/sign-in-core/src/";
  for (const [file, feature] of Object.entries({
    "better-auth/session.ts": "sign-in",
    "pages/islands/approval.ts": "approvals",
    "pages/islands/people.ts": "people",
    "pages/islands/machine.ts": "machines",
    "pages/islands/workspace.ts": "boards",
    "pages/islands/agent-surface/chart.ts": "assistant",
  }))
    assert.deepEqual(switchboardRoute(core + file).features, [feature]);
  assert.deepEqual(switchboardRoute("packages/app-host-cloudflare/src/assets.ts").features, [
    "sign-in",
    "approvals",
  ]);
  for (const name of ["person-link", "machine-login", "central-link"])
    assert.ok(touchesRouter(core + name + "/index.ts"));
  for (const file of [
    "packages/future/lib.ts",
    "drizzle/v1.sql",
    "package.json",
    "pnpm-lock.yaml",
  ]) {
    assert.ok(switchboardRoute(file).parity);
    assert.equal(switchboardRoute(file).features.length, 6);
  }
  for (const file of [
    "tsconfig.base.json",
    "vitest.config.ts",
    ".oxlintrc.json",
    "LICENSE",
    "CLA.md",
    "scripts/test.ts",
  ])
    assert.equal(switchboardRoute(file).kind, "nonProduct");
});
test("Switchboard filenames that carry Router links trigger the Router baseline", () => {
  for (const path of [
    "packages/sign-in-core/src/better-auth/machine-login-plugin.ts",
    "packages/sign-in-core/src/better-auth/person-link-mint-edge.ts",
    "packages/sign-in-core/src/better-auth/central-link-client.ts",
  ])
    assert.equal(touchesRouter(path), true, path);
  assert.equal(touchesRouter("packages/sign-in-core/src/better-auth/session.ts"), false);
  assert.equal(touchesRouter("docs/machine-login-plugin.md"), false);
});
test("PR fields ignore templates, blank lines and comments", () => {
  assert.deepEqual(
    parsePrBody(
      "<!-- Ticket / Deliverable: wrong -->\nTicket / Deliverable: <!-- hint -->\n\nJourneys touched:\n---",
    ),
    { ticket: null, journeysTouched: null },
  );
  assert.deepEqual(parsePrBody("**ticket / deliverable:**\n\nT-0269\nJOURNEYS TOUCHED: tools"), {
    ticket: "T-0269",
    journeysTouched: "tools",
  });
});

test("real CLI checks latest tag, both ranges, warnings, offline metadata and override", (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "release-git-"));
  t.after(() => rmSync(cwd, { recursive: true }));
  const git = (...args: string[]): string => readCommand(cwd, "git", args);
  git("init", "-q");
  git("remote", "add", "origin", "https://github.com/example/repo.git");
  function commit(subject: string): void {
    git("add", ".");
    git(
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "-c",
      "commit.gpgsign=false",
      "commit",
      "-qm",
      subject,
    );
  }
  writeFileSync(join(cwd, "README.md"), "base");
  commit("base");
  git("tag", "--no-sign", "v1.0.0");
  writeFileSync(join(cwd, "Cargo.toml"), '[workspace.package]\nversion="1.0.1"');
  commit("workspace");
  git("tag", "--no-sign", "v1.0.1");
  writeFileSync(join(cwd, "Cargo.toml"), '[workspace.package]\nversion="1.0.2"');
  mkdirSync(join(cwd, "agent-skills"));
  writeFileSync(join(cwd, "agent-skills", "help.md"), "help");
  commit("skill (#42)");
  const args = [
    "--router-dir",
    cwd,
    "--switchboard-dir",
    cwd,
    "--switchboard-unchanged-at",
    "HEAD",
    "--json",
    "--since",
    "v1.0.1",
  ];
  const cli = (...extra: string[]) =>
    spawnSync(
      process.execPath,
      [join(import.meta.dirname, "release-changes.ts"), ...args, "--no-gh", ...extra],
      { encoding: "utf8" },
    );
  const result = cli();
  assert.equal(result.status, 0, result.stderr);
  const report = releaseChangesReportSchema.parse(JSON.parse(result.stdout));
  assert.deepEqual(report.router.commits[0]?.versionBumpOnly, ["Cargo.toml"]);
  assert.deepEqual(report.requiredRouterJourneys, ["tools"]);
  assert.equal(report.switchboard.sinceSha, report.switchboard.untilSha);
  assert.match(report.warnings.join(), /Missing Ticket/u);
  assert.equal(cli("--require-links").status, 1);
  assert.equal(cli("--switchboard-since", "HEAD").status, 2);
  const linked = inventory([...args, "--require-links"], (dir, command, commandArgs) => {
    if (command === "git") return readCommand(dir, command, commandArgs);
    assert.equal(command, "gh");
    assert.deepEqual(commandArgs, [
      "pr",
      "view",
      "42",
      "--repo",
      "example/repo",
      "--json",
      "number,title,body,mergeCommit",
    ]);
    return JSON.stringify({
      number: 42,
      title: "skill",
      body: "Ticket / Deliverable: DEL-13\nJourneys touched: tools",
      mergeCommit: { oid: report.router.untilSha },
    });
  });
  assert.equal(linked.exit, 0);
  assert.equal(linked.report.router.commits[0]?.metadata?.title, "skill");
  args[args.length - 1] = "v1.0.0";
  assert.equal(cli().status, 2);
  const override = cli("--allow-non-latest-prod-tag");
  assert.equal(override.status, 0, override.stderr);
});
