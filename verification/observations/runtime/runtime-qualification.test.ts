import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createFileFixtureDirectory,
  createFixtureDirectory,
} from "../../test-support/fixture-directory.ts";
import { createHash } from "node:crypto";
import { chmodSync, mkdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  canonicalCheckoutBinary,
  qualifyGlobalClaude,
  qualifyNormalBinaries,
  qualifyWorkerHost,
  resolveGlobalClaude,
} from "./runtime-qualification.ts";

function executable(directory: string): string {
  mkdirSync(directory, { recursive: true });
  const path = join(directory, "claude");
  writeFileSync(path, "owned qualification fixture; never executed");
  chmodSync(path, 0o700);
  return path;
}

test("the worker proof Host is bound to its normal build path, exact signing identity and declared features", (): void => {
  const root = createFixtureDirectory("worker-host-qualification");
  try {
    const directory = join(root, "target/debug");
    mkdirSync(directory, { recursive: true });
    const path = join(directory, "provider-only-debug-host");
    writeFileSync(path, "owned proof Host bytes");
    const qualification = join(root, "qualification.json");
    const record = {
      target: "provider-only-debug-host",
      path,
      sha256: createHash("sha256").update("owned proof Host bytes").digest("hex"),
      testGuardFeatures: ["codex-router-host/runtime-test-support"],
    };
    writeFileSync(qualification, JSON.stringify({ binaries: [record] }));
    const signatureProbe = (): string =>
      "Identifier=dev.shravansunder.test.provider-only-debug-host\nTeamIdentifier=974QD84WVC\n";
    assert.deepEqual(
      qualifyWorkerHost({ qualification, repository: root, signatureProbe }),
      record,
    );
    assert.throws(
      () =>
        qualifyWorkerHost({
          qualification,
          repository: root,
          signatureProbe: (): string =>
            "Identifier=dev.shravansunder.test.provider-only-debug-host-other\nTeamIdentifier=974QD84WVC\n",
        }),
      /signing identity mismatch/,
    );
    writeFileSync(path, "different bytes");
    assert.throws(
      () => qualifyWorkerHost({ qualification, repository: root, signatureProbe }),
      /path or hash mismatch/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const proofHostBytes = "owned proof Host bytes";
const proofHostSignature = (): string =>
  "Identifier=dev.shravansunder.test.provider-only-debug-host\nTeamIdentifier=974QD84WVC\n";

/** Writes a proof Host into `targetDirectory/debug` and a qualification naming `recordedPath`. */
function writeProofHost(input: {
  readonly targetDirectory: string;
  readonly qualificationDirectory: string;
  readonly recordedPath?: string;
}): { readonly qualification: string; readonly binary: string } {
  const debug = join(input.targetDirectory, "debug");
  mkdirSync(debug, { recursive: true });
  const binary = join(debug, "provider-only-debug-host");
  writeFileSync(binary, proofHostBytes);
  const qualification = join(input.qualificationDirectory, "qualification.json");
  writeFileSync(
    qualification,
    JSON.stringify({
      binaries: [
        {
          target: "provider-only-debug-host",
          path: input.recordedPath ?? binary,
          sha256: createHash("sha256").update(proofHostBytes).digest("hex"),
          testGuardFeatures: ["codex-router-host/runtime-test-support"],
        },
      ],
    }),
  );
  return { qualification, binary };
}

test("a proof Host under a checkout whose target directory is a managed symlink qualifies through either spelling", (): void => {
  const root = createFileFixtureDirectory("worker-host-managed-target");
  try {
    const checkout = join(root, "checkout");
    const managedTarget = join(root, "cache/targets/v1/checkout-digest");
    mkdirSync(checkout);
    const { binary } = writeProofHost({
      targetDirectory: managedTarget,
      qualificationDirectory: root,
    });
    symlinkSync(managedTarget, join(checkout, "target"));
    for (const recordedPath of [binary, join(checkout, "target/debug/provider-only-debug-host")]) {
      const { qualification } = writeProofHost({
        targetDirectory: managedTarget,
        qualificationDirectory: root,
        recordedPath,
      });
      assert.equal(
        qualifyWorkerHost({
          qualification,
          repository: checkout,
          signatureProbe: proofHostSignature,
        }).path,
        recordedPath,
      );
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a correctly hashed and signed proof Host from a sibling worktree is rejected for the declared checkout", (): void => {
  const root = createFileFixtureDirectory("worker-host-sibling-worktree");
  try {
    const declared = join(root, "declared");
    const sibling = join(root, "sibling");
    mkdirSync(declared);
    mkdirSync(sibling);
    const managedTarget = join(root, "cache/targets/v1/declared-digest");
    writeProofHost({ targetDirectory: managedTarget, qualificationDirectory: root });
    symlinkSync(managedTarget, join(declared, "target"));
    const { qualification } = writeProofHost({
      targetDirectory: join(sibling, "target"),
      qualificationDirectory: root,
    });
    assert.throws(
      () =>
        qualifyWorkerHost({
          qualification,
          repository: declared,
          signatureProbe: proofHostSignature,
        }),
      /proof Host source\/build path or hash mismatch/,
    );
    rmSync(join(declared, "target"));
    assert.throws(
      () =>
        qualifyWorkerHost({
          qualification,
          repository: declared,
          signatureProbe: proofHostSignature,
        }),
      /proof Host source\/build path or hash mismatch/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a checkout binary resolves through a managed target symlink, stays checkout-rooted and is absent when missing", (): void => {
  const root = createFileFixtureDirectory("canonical-checkout-binary");
  try {
    const checkout = join(root, "checkout");
    const managedTarget = join(root, "cache/targets/v1/checkout-digest");
    mkdirSync(checkout);
    const { binary } = writeProofHost({
      targetDirectory: managedTarget,
      qualificationDirectory: root,
    });
    const relative = "target/debug/provider-only-debug-host";
    assert.equal(canonicalCheckoutBinary(checkout, relative), undefined);
    symlinkSync(managedTarget, join(checkout, "target"));
    assert.equal(canonicalCheckoutBinary(checkout, relative), realpathSync(binary));
    const sibling = writeProofHost({
      targetDirectory: join(root, "sibling/target"),
      qualificationDirectory: root,
    });
    assert.notEqual(canonicalCheckoutBinary(checkout, relative), realpathSync(sibling.binary));
    assert.equal(canonicalCheckoutBinary(join(root, "missing-checkout"), relative), undefined);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a Router-only startup qualification still requires its debug team and returns only verified targets", (): void => {
  const root = createFixtureDirectory("router-only-qualification");
  try {
    const path = join(root, "codex-router");
    writeFileSync(path, "owned Router bytes");
    const qualification = join(root, "qualification.json");
    writeFileSync(
      qualification,
      JSON.stringify({
        binaries: [
          {
            target: "codex-router",
            path,
            sha256: createHash("sha256").update("owned Router bytes").digest("hex"),
            testGuardFeatures: [],
          },
          {
            target: "agent-sessions",
            path: "/never-opened",
            sha256: "0".repeat(64),
            testGuardFeatures: [],
          },
        ],
      }),
    );
    const signature = (): string =>
      "Identifier=dev.shravansunder.codex-router.debug\nTeamIdentifier=974QD84WVC\n";
    assert.deepEqual(
      [...qualifyNormalBinaries(qualification, signature, ["codex-router"]).keys()],
      ["codex-router"],
    );
    assert.throws(
      () =>
        qualifyNormalBinaries(
          qualification,
          (): string => "Identifier=dev.shravansunder.codex-router.debug\nTeamIdentifier=wrong\n",
          ["codex-router"],
        ),
      /debug signing identity mismatch/,
    );
    assert.throws(
      () => qualifyNormalBinaries(qualification, signature),
      /qualified binary missing: agent-collaboration/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("global Claude qualification records the canonical executable and exact hash without executing it", (): void => {
  const root = createFixtureDirectory("global-qualification");
  try {
    const binary = executable(join(root, "global-bin"));
    const alias = join(root, "planned-claude");
    symlinkSync(binary, alias);
    assert.deepEqual(qualifyGlobalClaude(alias, join(root, "global-bin")), {
      canonicalPath: realpathSync(binary),
      sha256: createHash("sha256")
        .update("owned qualification fixture; never executed")
        .digest("hex"),
    });
    const packageFile = executable(join(root, "project/node_modules/.bin"));
    symlinkSync(join(root, "project/node_modules/.bin"), join(root, "package-alias"));
    assert.equal(
      resolveGlobalClaude(
        [
          "relative/bin",
          join(root, "project/node_modules/.bin"),
          join(root, "package-alias"),
          join(root, "global-bin"),
        ].join(":"),
      ),
      realpathSync(binary),
    );
    assert.throws(
      () => qualifyGlobalClaude(packageFile, join(root, "global-bin")),
      /differs from qualified Host PATH/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("transient and SDK Claude aliases are rejected while the ordinary global package target is allowed", (): void => {
  const root = createFixtureDirectory("global-aliases");
  try {
    for (const [index, path] of [
      "_npx/fixture",
      "dlx/fixture",
      "node_modules/claude-agent-sdk-darwin-arm64",
      "node_modules/@anthropic-ai+claude-agent-sdk-fixture",
    ].entries()) {
      const target = executable(join(root, path));
      const directory = join(root, `alias-${index}`);
      mkdirSync(directory);
      symlinkSync(target, join(directory, "claude"));
      assert.throws(() => resolveGlobalClaude(directory), /unavailable on Host PATH/);
    }
    const global = executable(join(root, "global/lib/node_modules/@anthropic-ai/claude-code/bin"));
    const bin = join(root, "global/bin");
    mkdirSync(bin);
    symlinkSync(global, join(bin, "claude"));
    assert.equal(resolveGlobalClaude(bin), realpathSync(global));
    chmodSync(global, 0o600);
    assert.throws(() => resolveGlobalClaude(bin), /unavailable on Host PATH/);
    mkdirSync(join(root, "directory/claude"), { recursive: true });
    assert.throws(() => resolveGlobalClaude(join(root, "directory")), /unavailable on Host PATH/);
    for (const search of [undefined, "", "relative/bin"])
      assert.throws(() => resolveGlobalClaude(search), /unavailable on Host PATH/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("normal binary qualification checks hashes, test features and debug identity against a codesign probe", (): void => {
  const root = createFixtureDirectory("binary-qualification");
  try {
    const binaries = ["codex-router", "agent-collaboration", "agent-sessions"].map((target) => {
      const path = join(root, target);
      writeFileSync(path, target);
      return {
        target,
        path,
        sha256: createHash("sha256").update(target).digest("hex"),
        testGuardFeatures: [],
      };
    });
    const qualification = join(root, "qualification.json");
    writeFileSync(qualification, JSON.stringify({ binaries }));
    const probe = (path: string): string =>
      `Identifier=dev.shravansunder.${path.split("/").at(-1)}.debug\nTeamIdentifier=974QD84WVC\n`;
    assert.equal(qualifyNormalBinaries(qualification, probe).size, 3);
    assert.throws(
      () => qualifyNormalBinaries(qualification, () => "Identifier=wrong\n"),
      /debug signing identity mismatch/,
    );
    writeFileSync(join(root, "codex-router"), "changed bytes");
    assert.throws(
      () => qualifyNormalBinaries(qualification, probe),
      /binary hash or normal-build mismatch/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
