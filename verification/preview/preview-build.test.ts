import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { buildReceiptSchema, sha512, type BuildReceipt } from "../release/release-schemas.ts";
import type { RunCommand } from "../release/candidate-binaries.ts";
import {
  assertSourcesUnchanged,
  previewHostBuild,
  receiptForRunningHost,
  requireSigned,
  stageRouterBinaries,
  verifySignatureOutput,
  sourceDigest,
  type RouterBuild,
} from "./preview-build.ts";
import { millisecondsUntilTickets, serverSettings, totpCode } from "./preview-central-signin.ts";
import { launchProcess } from "./preview-down.ts";
import { daemonIsReady, requireNoEntitlements } from "./preview-tui.ts";

test("a signed program must match the team, distribution authority, runtime and identifier", () => {
  const identifier = "dev.shravansunder.codex-router.debug";
  const valid = `Identifier=${identifier}
CodeDirectory v=20500 size=104 flags=0x10300(hard,kill,runtime)
Authority=Developer ID Application: Example
TeamIdentifier=974QD84WVC`;
  const verify = (metadata: string): void =>
    verifySignatureOutput("codex-router", metadata, [identifier]);
  verify(valid);
  for (const invalid of [
    valid.replace(identifier, "dev.shravansunder.other.debug"),
    valid.replace("Developer ID Application", "Apple Development"),
    valid.replace(",runtime", ""),
    valid.replace("974QD84WVC", "974QD84WVCX"),
  ])
    assert.throws(() => verify(invalid), /not signed by team/u);
});

let scratch: string | undefined;
after(() => {
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});
let folders = 0;
function folder(name = "case"): string {
  scratch ??= mkdtempSync("/private/tmp/sbp-build-");
  const path = join(scratch, `${name}${(folders += 1)}`);
  mkdirSync(path, { mode: 0o700 });
  return path;
}

const commit = "0123456789abcdef0123456789abcdef01234567";
const digest = "a".repeat(128);

test("the receipt names the Host that listens, and stays one that a release check reads", () => {
  const host = join(folder(), "preview-router-host");
  writeFileSync(host, "the Host");
  const receipt: BuildReceipt = {
    schemaVersion: 1,
    routerCommit: commit,
    routerDirty: false,
    routerVersion: "0.1.276",
    routerBinaryPath: "/checkout/codex-router",
    routerBinaryInode: "1",
    expectedRouterBinarySha512: digest,
    cliBinaryPath: "/checkout/agent-collaboration",
    cliBinaryInode: "2",
    cliBinarySha512: digest,
    recordedAt: "2026-12-28T12:00:00.000Z",
  };
  const bound = buildReceiptSchema.parse(receiptForRunningHost(receipt, host));
  assert.equal(bound.routerBinaryPath, host);
  assert.equal(bound.routerBinaryInode, String(statSync(host).ino));
  assert.notEqual(bound.expectedRouterBinarySha512, digest);
  assert.equal(bound.cliBinaryPath, receipt.cliBinaryPath);
});

test("the preview Host is built alone, so its test features reach no other program", () => {
  const command = previewHostBuild.join(" ");
  assert.equal(command.match(/ -p /gu)?.length, 1);
  assert.match(command, /-p codex-router-debug-hosts --features preview-host/u);
  assert.match(command, /--bin preview-router-host/u);
});

test("an unsigned or ad-hoc signed program is refused before it can start", async () => {
  const directory = folder();
  const adHoc = join(directory, "ad-hoc");
  if (process.platform === "darwin") {
    copyFileSync("/usr/bin/true", adHoc);
    chmodSync(adHoc, 0o700);
    // Apple's own signature comes off; what is left is what a plain Cargo build carries.
    assert.equal(spawnSync("codesign", ["--force", "--sign", "-", adHoc]).status, 0);
  } else {
    writeFileSync(adHoc, "#!/bin/sh\nexit 0\n", { mode: 0o700 });
  }
  assert.throws(() => requireSigned(adHoc), /not signed by team 974QD84WVC/u);
  assert.throws(() => requireSigned("/usr/bin/true"), /not signed by team/u, "another team");
  await assert.rejects(
    launchProcess({
      role: "unsigned",
      command: [adHoc],
      environment: {},
      directory,
      log: join(directory, "log"),
    }),
    /it was not started/u,
  );
  assert.ok(!existsSync(join(directory, "log")), "refused before anything was opened");
});

test("a person's program may not carry entitlements", () => {
  const answering =
    (stdout: string): RunCommand =>
    () => ({ status: 0, stdout, stderr: "" });
  requireNoEntitlements("/app", answering(""));
  requireNoEntitlements("/app", answering('<plist version="1.0"><dict></dict></plist>'));
  assert.throws(
    () =>
      requireNoEntitlements(
        "/app",
        answering("<dict><key>com.apple.security.cs.allow-jit</key><true/></dict>"),
      ),
    /carries entitlements/u,
  );
});

test("a Central that signs no tickets is named as the reason, at once", () => {
  const listening = "daemon-ready addr=127.0.0.1:52054\n";
  assert.equal(daemonIsReady(listening), false);
  assert.equal(daemonIsReady(`${listening}daemon-central-authority-ready sync=1\n`), true);
  assert.throws(
    () => daemonIsReady(`${listening}daemon-central-authority-lost reason=unavailable\n`),
    /no ticket signing key/u,
  );
});

test("a changed or a new source file ends the reuse of a build", () => {
  const repository = folder("sources");
  const git = (...args: string[]): void => {
    const identity = [
      "-c",
      "user.name=t",
      "-c",
      "user.email=t@t.invalid",
      "-c",
      "commit.gpgsign=false",
    ];
    assert.equal(spawnSync("git", [...identity, ...args], { cwd: repository }).status, 0);
  };
  const run: RunCommand = (cwd, command, args) => {
    const { status, stdout, stderr } = spawnSync(command, args, { cwd, encoding: "utf8" });
    return { status: status ?? 1, stdout, stderr };
  };
  mkdirSync(join(repository, "crates"));
  for (const name of ["Cargo.toml", "Cargo.lock", "crates/one.rs"])
    writeFileSync(join(repository, name), name);
  git("init", "--quiet");
  git("add", ".");
  git("commit", "--quiet", "-m", "sources");
  const first = sourceDigest(repository, run);
  writeFileSync(join(repository, "notes.md"), "not a build input");
  assert.equal(sourceDigest(repository, run), first);
  git("add", "notes.md");
  git("commit", "--quiet", "-m", "notes");
  assert.equal(sourceDigest(repository, run), first, "a docs commit reuses the Rust build");
  writeFileSync(join(repository, "crates/two.rs"), "new");
  const second = sourceDigest(repository, run);
  assert.notEqual(second, first);
  writeFileSync(join(repository, "crates/two.rs"), "changed");
  assert.notEqual(sourceDigest(repository, run), second);
  writeFileSync(join(repository, "crates/one.rs"), "edited");
  assert.throws(
    () => assertSourcesUnchanged(repository, run, second),
    /crates\/one.rs, crates\/two.rs/u,
  );
  mkdirSync(join(repository, "scripts"));
  for (const path of ["rust-toolchain.toml", "scripts/cargo_debug_signing_runner.sh"]) {
    for (const content of ["new", "edited"]) {
      const before = sourceDigest(repository, run);
      writeFileSync(join(repository, path), content);
      assert.notEqual(sourceDigest(repository, run), before, path);
    }
  }
});

test("Central and Sign-in are told the same names, all of them on loopback", () => {
  const { central, signIn } = serverSettings({
    stateDirectory: "/p",
    centralPort: 45003,
    signInPort: 45004,
    codexRouter: "/r",
    signInHost: "/s",
    environment: {},
  });
  const trust = central["signIn"] as Record<string, string>;
  const configuration = signIn["configuration"] as Record<string, unknown>;
  assert.equal(trust["audience"], configuration["centralIdentityAudience"]);
  assert.equal(trust["webLinkAudience"], configuration["centralWebLinkAudience"]);
  assert.equal(trust["publicOrigin"], configuration["centralPublicOrigin"]);
  assert.equal(trust["issuer"], "http://127.0.0.1:45004");
  assert.deepEqual(configuration["turnstile"], { kind: "disabled-for-staging" });
  assert.equal(signIn["centralSocketPath"], "/p/central/signin.sock");
  assert.equal(central["ticketSigningKekFile"], "/p/central-keys/ticket-signing.json");
});

test("the app waits exactly as long as Central's new signing key must", () => {
  const nowMs = 1_000_000;
  const staged = { lifecycle: "staged" as const, earliestActivateAtMs: nowMs + 540_000 };
  const active = { lifecycle: "active" as const, earliestActivateAtMs: null };
  const retired = { lifecycle: "retired" as const, earliestActivateAtMs: null };
  assert.equal(millisecondsUntilTickets({ result: "listed", nowMs, keys: [staged] }), 540_000);
  assert.equal(millisecondsUntilTickets({ result: "listed", nowMs, keys: [staged, active] }), 0);
  const later = { result: "listed" as const, nowMs: nowMs + 600_000, keys: [staged] };
  assert.equal(millisecondsUntilTickets(later), 0);
  assert.throws(
    () => millisecondsUntilTickets({ result: "listed", nowMs, keys: [retired] }),
    /no ticket signing key/u,
  );
});

test("one-time codes are those of RFC 6238", () => {
  const address = (digits: number): string =>
    `otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=${digits}&period=30`;
  assert.equal(totpCode(address(8), 59_000), "94287082");
  assert.equal(totpCode(address(8), 1_111_111_109_000), "07081804");
  assert.equal(totpCode(address(6), 59_000), "287082");
});

function makeSourceBuild(sourceDir: string): {
  readonly build: RouterBuild;
  readonly digests: {
    readonly codexRouter: string;
    readonly agentCollaboration: string;
    readonly previewRouterHost: string;
  };
} {
  const routerBytes = "codex-router-staged-fixture";
  const cliBytes = "agent-collaboration-staged-fixture";
  const hostBytes = "preview-router-host-staged-fixture";
  const routerPath = join(sourceDir, "codex-router");
  const cliPath = join(sourceDir, "agent-collaboration");
  const hostPath = join(sourceDir, "preview-router-host");
  writeFileSync(routerPath, routerBytes, { mode: 0o700 });
  writeFileSync(cliPath, cliBytes, { mode: 0o700 });
  writeFileSync(hostPath, hostBytes, { mode: 0o700 });
  const digests = {
    codexRouter: sha512(routerBytes),
    agentCollaboration: sha512(cliBytes),
    previewRouterHost: sha512(hostBytes),
  };
  const receipt: BuildReceipt = {
    schemaVersion: 1,
    routerCommit: commit,
    routerDirty: false,
    routerVersion: "0.1.294",
    routerBinaryPath: hostPath,
    routerBinaryInode: String(statSync(hostPath, { bigint: true }).ino),
    expectedRouterBinarySha512: digests.previewRouterHost,
    cliBinaryPath: cliPath,
    cliBinaryInode: String(statSync(cliPath, { bigint: true }).ino),
    cliBinarySha512: digests.agentCollaboration,
    recordedAt: "2027-01-02T09:00:00.000Z",
  };
  return {
    digests,
    build: {
      checkout: { directory: sourceDir, commit, dirty: false },
      receipt,
      binaries: {
        codexRouter: { path: routerPath, sha512: digests.codexRouter },
        agentCollaboration: { path: cliPath, sha512: digests.agentCollaboration },
        previewRouterHost: { path: hostPath, sha512: digests.previewRouterHost },
      },
    },
  };
}

test("stageRouterBinaries copies binaries into 0700 staging, updates receipt, and survives source eviction", () => {
  const sourceDir = folder("stage-src");
  const stageDir = join(folder("stage-dst"), "router-bin");
  const { build, digests } = makeSourceBuild(sourceDir);
  const originalSnapshot = structuredClone(build);
  const verified: { readonly executable: string; readonly ids: readonly string[] | undefined }[] =
    [];

  const staged = stageRouterBinaries(build, stageDir, (executable, expectedIdentifiers) => {
    verified.push({ executable, ids: expectedIdentifiers });
    return executable;
  });

  assert.deepEqual(build, originalSnapshot, "input RouterBuild must not be mutated");
  assert.equal(statSync(stageDir).mode & 0o777, 0o700);
  assert.equal(staged.checkout, build.checkout);
  assert.deepEqual(verified, [
    {
      executable: join(stageDir, "codex-router"),
      ids: ["dev.shravansunder.codex-router.debug", "dev.shravansunder.codex-router"],
    },
    {
      executable: join(stageDir, "agent-collaboration"),
      ids: ["dev.shravansunder.agent-collaboration.debug", "dev.shravansunder.agent-collaboration"],
    },
    {
      executable: join(stageDir, "preview-router-host"),
      ids: ["dev.shravansunder.test.preview-router-host"],
    },
  ]);
  for (const [name, binary, expectedDigest] of [
    ["codex-router", staged.binaries.codexRouter, digests.codexRouter],
    ["agent-collaboration", staged.binaries.agentCollaboration, digests.agentCollaboration],
    ["preview-router-host", staged.binaries.previewRouterHost, digests.previewRouterHost],
  ] as const) {
    assert.equal(binary.path, join(stageDir, name));
    assert.equal(binary.sha512, expectedDigest);
    assert.equal(statSync(binary.path).mode & 0o777, 0o700);
  }

  const parsedReceipt = buildReceiptSchema.parse(staged.receipt);
  assert.equal(parsedReceipt.routerBinaryPath, staged.binaries.previewRouterHost.path);
  assert.equal(
    parsedReceipt.routerBinaryInode,
    String(statSync(staged.binaries.previewRouterHost.path, { bigint: true }).ino),
  );
  assert.notEqual(parsedReceipt.routerBinaryInode, build.receipt.routerBinaryInode);
  assert.equal(parsedReceipt.expectedRouterBinarySha512, digests.previewRouterHost);
  assert.equal(parsedReceipt.cliBinaryPath, staged.binaries.agentCollaboration.path);
  assert.equal(
    parsedReceipt.cliBinaryInode,
    String(statSync(staged.binaries.agentCollaboration.path, { bigint: true }).ino),
  );
  assert.notEqual(parsedReceipt.cliBinaryInode, build.receipt.cliBinaryInode);
  assert.equal(parsedReceipt.cliBinarySha512, digests.agentCollaboration);

  // Simulate concurrent `mbx gc --automatic` evicting target/debug binaries.
  rmSync(sourceDir, { recursive: true, force: true });
  assert.ok(!existsSync(build.binaries.codexRouter.path));
  assert.ok(!existsSync(build.binaries.agentCollaboration.path));
  assert.ok(!existsSync(build.binaries.previewRouterHost.path));

  for (const [binary, expectedDigest] of [
    [staged.binaries.codexRouter, digests.codexRouter],
    [staged.binaries.agentCollaboration, digests.agentCollaboration],
    [staged.binaries.previewRouterHost, digests.previewRouterHost],
  ] as const) {
    assert.ok(existsSync(binary.path), `staged binary survived eviction: ${binary.path}`);
    assert.equal(binary.sha512, expectedDigest);
  }
  assert.equal(
    String(statSync(parsedReceipt.routerBinaryPath, { bigint: true }).ino),
    parsedReceipt.routerBinaryInode,
  );
  assert.equal(
    String(statSync(parsedReceipt.cliBinaryPath, { bigint: true }).ino),
    parsedReceipt.cliBinaryInode,
  );
});

test("stageRouterBinaries fails closed on signature failure, missing source, or source digest mismatch", () => {
  const sourceDir = folder("stage-fail");
  const { build } = makeSourceBuild(sourceDir);

  assert.throws(
    () => stageRouterBinaries(build, join(folder("unsigned"), "router-bin")),
    /not signed by team 974QD84WVC/u,
  );

  assert.throws(
    () =>
      stageRouterBinaries(build, join(folder("bad-sig"), "router-bin"), () => {
        throw new Error("signature rejected");
      }),
    /signature rejected/u,
  );

  writeFileSync(build.binaries.previewRouterHost.path, "mutated-mid-copy", { mode: 0o700 });
  assert.throws(
    () => stageRouterBinaries(build, join(folder("mutated"), "router-bin"), (path) => path),
    /digest|sha512|changed/u,
  );

  for (const key of ["codexRouter", "agentCollaboration", "previewRouterHost"] as const) {
    const missingDir = folder(`missing-${key}`);
    const { build: missingBuild } = makeSourceBuild(missingDir);
    rmSync(missingBuild.binaries[key].path);
    assert.throws(
      () =>
        stageRouterBinaries(
          missingBuild,
          join(folder(`stage-missing-${key}`), "router-bin"),
          (path) => path,
        ),
      /ENOENT/u,
      `missing ${key} must fail closed`,
    );
  }
});
