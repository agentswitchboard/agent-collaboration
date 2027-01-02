import assert from "node:assert/strict";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { requireDurablePlace, requireSeparatePlace } from "./preview-accounts.ts";
import { reportedAddresses } from "./preview-report.ts";
import { addressesSchema } from "./preview-schemas.ts";
import { liveProviders } from "./preview-providers.ts";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import {
  configPath,
  parseSettings,
  previewConfigSchema,
  saveSettings,
  validatedSettings,
  withSettings,
} from "./preview-config.ts";
import { findWebsite } from "./preview-build.ts";
import type { RunCommand } from "../release/candidate-binaries.ts";

test("settings path uses CLI, environment, XDG, then account home", () => {
  const env = { XDG_CONFIG_HOME: "/xdg", SWITCHBOARD_PREVIEW_CONFIG: "/override" };
  assert.equal(configPath("/cli", env, "/owner"), "/cli");
  assert.equal(configPath(undefined, env, "/owner"), "/override");
  assert.equal(
    configPath(undefined, { XDG_CONFIG_HOME: "/xdg" }, "/owner"),
    "/xdg/switchboard-preview/config.json",
  );
  assert.equal(
    configPath(undefined, {}, "/owner"),
    "/owner/.config/switchboard-preview/config.json",
  );
  assert.throws(() => configPath("relative", {}, "/owner"));
});
test("malformed settings, secret fields, protected ports and relative paths fail closed", () => {
  assert.throws(() => parseSettings("{"));
  for (const invalid of [
    { schemaVersion: 2 },
    { secret: "value" },
    { macARoot: "relative" },
    { claudeProxyPort: 45001 },
    { claudeProxyPort: 19742, claudeTokenFile: "/token" },
    { codexProxyPort: 18992 },
    { codexTokenFile: "/token" },
    { codexProxyPort: 19742, codexTokenFile: "/token" },
    { reuseBuilt: 1 },
  ]) {
    assert.throws(() => parseSettings(JSON.stringify({ schemaVersion: 1, ...invalid })));
  }
  assert.throws(() =>
    validatedSettings({ "claude-proxy-port": "0", "claude-token-file": "/token" }),
  );
  assert.throws(
    () => saveSettings({ config: join(import.meta.dirname, "config.json") }),
    /Git checkout/u,
  );
});
test("Codex proxy settings round-trip and exclude production paths through links", (context) => {
  const home = mkdtempSync(join(import.meta.dirname, "codex-proxy-"));
  context.after(() => rmSync(home, { recursive: true, force: true }));
  const token = join(home, ".codex-router-debug", "token");
  mkdirSync(join(home, ".codex-router-debug"));
  writeFileSync(token, "preview");
  const options = { "codex-proxy-port": "18992", "codex-token-file": token };
  const saved = parseSettings(JSON.stringify(validatedSettings(options)));
  assert.equal(saved.codexProxyPort, 18992);
  assert.equal(saved.codexTokenFile, token);
  const restored = withSettings({}, saved);
  assert.deepEqual(liveProviders(restored, home).codex, { port: 18992, token });
  assert.throws(() => liveProviders({ "codex-proxy-port": "18992" }, home), /together/u);
  assert.throws(() => liveProviders({ "codex-token-file": token }, home), /together/u);
  for (const name of [".codex", ".codex-router"]) {
    mkdirSync(join(home, name));
    const file = join(home, name, "token");
    writeFileSync(file, "protected");
    const link = join(home, name + "-alias");
    symlinkSync(file, link);
    for (const path of [file, link])
      assert.throws(
        () => liveProviders({ ...options, "codex-token-file": path }, home),
        /production/u,
      );
  }
});
test("restart state retains the Codex route while reports omit its private path", () => {
  const id = "019f0000-0000-7000-8000-000000000001";
  const mac = {
    label: "Preview",
    accounts: { kind: "none" },
    machineId: id,
    serviceId: "preview",
    proxyPort: 45001,
    mcpPort: 45002,
    routerRoot: "/root",
    home: "/home",
    codexHome: "/codex",
    serviceDirectory: "/service",
    folder: "/work",
  };
  const codexProxy = { port: 18992, tokenFile: "/private/fixture" };
  const saved = addressesSchema.parse({
    centralOrigin: "http://127.0.0.1:45003",
    centralLinkOrigin: "ws://127.0.0.1:45004",
    signInOrigin: "http://127.0.0.1:45005",
    organizationId: id,
    ownerPersonId: id,
    workspaceId: id,
    areaId: id,
    callerSessionId: id,
    liveCodex: true,
    macs: [
      { ...mac, name: "mac-a", codexProxy },
      { ...mac, name: "mac-b" },
    ],
  });
  const report = reportedAddresses(saved);
  assert.equal(report.liveCodex, true);
  assert.ok(!JSON.stringify(report).includes(codexProxy.tokenFile));
  assert.deepEqual(saved.macs[0].codexProxy, codexProxy);
  assert.equal(saved.macs[1].codexProxy, undefined);
});
test("CLI paths, port and build switches override only their saved settings", () => {
  const saved = previewConfigSchema.parse({
    schemaVersion: 1,
    switchboardDir: "/website",
    tuiDir: "/app",
    claudeProxyPort: 45000,
    claudeTokenFile: "/token",
  });
  const merged = withSettings({ "tui-dir": "/replacement", "claude-proxy-port": "45001" }, saved);
  assert.equal(merged["tui-dir"], "/replacement");
  assert.equal(merged["switchboard-dir"], "/website");
  assert.equal(merged["claude-proxy-port"], "45001");
  assert.equal(merged["claude-token-file"], "/token");
  assert.equal(merged["reuse-built"], true);
  assert.equal(withSettings({ rebuild: true }, saved)["reuse-built"], false);
  assert.equal(withSettings({ "no-reuse-built": true }, saved)["reuse-built"], false);
  assert.equal(
    withSettings({ "reuse-built": true }, { ...saved, reuseBuilt: false })["reuse-built"],
    true,
  );
  assert.equal(withSettings({})["reuse-built"], undefined);
});
test("website status excludes untracked files and rebuilds exactly missing or older output", () => {
  for (const initial of [undefined, 999, 1000, 1001]) {
    let modified = initial;
    let builds = 0;
    const run: RunCommand = (_cwd, command, args) => {
      if (args[0] === "status")
        assert.deepEqual(args, ["status", "--porcelain", "--untracked-files=no"]);
      if (command === "pnpm") {
        assert.deepEqual(args, ["--filter", "@agent-collaboration/sign-in-host-node...", "build"]);
        builds += 1;
        modified = 1001;
      }
      return {
        status: 0,
        stdout: args[0] === "log" ? "1" : args[0] === "rev-parse" ? "a".repeat(40) : "",
        stderr: "",
      };
    };
    const website = findWebsite({
      switchboardDir: "/website",
      allowDirty: false,
      run,
      modifiedAt: () => modified,
    });
    assert.equal(website.checkout.dirty, false);
    assert.equal(builds, initial === undefined || initial < 1000 ? 1 : 0);
  }
});
test("tracked website changes still require permission", () => {
  assert.throws(
    () =>
      findWebsite({
        switchboardDir: "/website",
        allowDirty: false,
        run: (_cwd, _command, args) => ({
          status: 0,
          stdout: args[0] === "status" ? " M tracked" : "a".repeat(40),
          stderr: "",
        }),
      }),
    /uncommitted/u,
  );
});

test("requireDurablePlace rejects ephemeral temporary roots and symlinks while allowing durable paths", (context) => {
  const scratchBase = mkdtempSync(join(import.meta.dirname, "durable-place-"));
  context.after(() => rmSync(scratchBase, { recursive: true, force: true }));
  const linkToTmp = join(scratchBase, "link-to-tmp");
  const danglingToTmp = join(scratchBase, "dangling-to-tmp");
  symlinkSync("/private/tmp", linkToTmp);
  symlinkSync("/private/tmp/sb-dangling-durable-check", danglingToTmp);

  for (const ephemeral of [
    "/tmp",
    "/tmp/sb-root",
    "/private/tmp",
    "/private/tmp/sb-root",
    "/var/tmp",
    "/var/tmp/sb-root",
    "/private/var/tmp",
    "/private/var/tmp/sb-root",
    "/System/Volumes/Data/private/tmp/sb-root",
    tmpdir(),
    join(tmpdir(), "sb-root"),
    ...(process.platform === "darwin" ? ["/private/TMP/sb-root"] : []),
    linkToTmp,
    join(linkToTmp, "nested"),
    danglingToTmp,
    join(danglingToTmp, "nested"),
  ]) {
    assert.throws(() => requireDurablePlace(ephemeral), /ephemeral temporary storage/u, ephemeral);
  }

  // Also test live, dangling, and relative dangling symlinks inside a symlinked parent against a
  // sibling ephemeral root so resolution is verified even if the checkout itself lives under /tmp.
  const customEphemeral = join(scratchBase, "ephemeral");
  const customHolder = join(scratchBase, "holder");
  const deepParent = join(customHolder, "deep", "nested");
  const shortParentLink = join(scratchBase, "short-parent");
  mkdirSync(customEphemeral, { mode: 0o700 });
  mkdirSync(deepParent, { recursive: true, mode: 0o700 });
  symlinkSync(deepParent, shortParentLink);
  const customLiveLink = join(customHolder, "live-link");
  const customDanglingLink = join(customHolder, "dangling-link");
  const relDanglingInDeep = join(deepParent, "rel-dangling");
  symlinkSync(customEphemeral, customLiveLink);
  symlinkSync(join(customEphemeral, "missing-leaf"), customDanglingLink);
  // From deepParent (<base>/holder/deep/nested), ../../../ephemeral/missing points into customEphemeral,
  // whereas resolving against unresolved shortParentLink (<base>/short-parent) would overshoot!
  symlinkSync("../../../ephemeral/missing-leaf", relDanglingInDeep);
  for (const target of [
    customLiveLink,
    join(customLiveLink, "nested"),
    customDanglingLink,
    join(customDanglingLink, "nested"),
    join(shortParentLink, "rel-dangling"),
    join(shortParentLink, "rel-dangling", "child"),
  ]) {
    assert.throws(
      () => requireDurablePlace(target, [customEphemeral]),
      /ephemeral temporary storage/u,
      target,
    );
  }
  assert.equal(requireDurablePlace(customHolder, [customEphemeral]), realpathSync(customHolder));

  const existingDurableDir = dirname(process.execPath);
  assert.equal(
    requireDurablePlace("/durable-preview-root/central"),
    "/durable-preview-root/central",
  );
  assert.equal(requireDurablePlace("/tmp-durable/root"), "/tmp-durable/root");
  assert.equal(requireDurablePlace(existingDurableDir), realpathSync(existingDurableDir));

  // Permission errors in requireSeparatePlace and requireDurablePlace must fail closed (NB3).
  if (process.getuid?.() !== 0) {
    const locked = join(scratchBase, "locked-dir");
    mkdirSync(locked, { mode: 0o700 });
    const inner = join(locked, "child");
    mkdirSync(inner, { mode: 0o700 });
    chmodSync(locked, 0o000);
    try {
      assert.throws(() => requireSeparatePlace(inner), { code: "EACCES" });
      assert.throws(() => requireDurablePlace(inner, [customEphemeral]), { code: "EACCES" });
    } finally {
      chmodSync(locked, 0o700);
    }
  }
});

test("validatedSettings rejects ephemeral paths and symlinks across all durable options and accepts durable ones", (context) => {
  const scratchBase = mkdtempSync(join(import.meta.dirname, "durable-settings-"));
  const ephemeralTarget = mkdtempSync("/private/tmp/sbp-ephemeral-cfg-");
  context.after(() => {
    rmSync(scratchBase, { recursive: true, force: true });
    rmSync(ephemeralTarget, { recursive: true, force: true });
  });

  const checkoutIsDurable = (() => {
    try {
      requireDurablePlace(scratchBase);
      return true;
    } catch {
      return false;
    }
  })();

  const dirs = checkoutIsDurable
    ? {
        switchboard: join(scratchBase, "switchboard"),
        tui: join(scratchBase, "tui"),
        tuiBin: join(scratchBase, "tui-bin"),
        tuiScripts: join(scratchBase, "tui-scripts"),
      }
    : {
        switchboard: dirname(process.execPath),
        tui: dirname(process.execPath),
        tuiBin: dirname(process.execPath),
        tuiScripts: dirname(process.execPath),
      };
  if (checkoutIsDurable) {
    for (const dir of Object.values(dirs)) mkdirSync(dir, { mode: 0o700 });
  }

  const linkToExistingTmp = join(scratchBase, "link-existing-tmp");
  const linkToDanglingTmp = join(scratchBase, "link-dangling-tmp");
  symlinkSync(ephemeralTarget, linkToExistingTmp);
  symlinkSync("/private/tmp/sb-dangling-root", linkToDanglingTmp);

  const durableFlags = [
    "switchboard-dir",
    "tui-dir",
    "tui-bin-dir",
    "tui-scripts-dir",
    "central-root",
    "mac-a-root",
    "mac-b-root",
  ] as const;

  for (const flag of durableFlags) {
    for (const badPath of [
      "/tmp/sb-bad",
      "/private/tmp/sb-bad",
      "/var/tmp/sb-bad",
      join(tmpdir(), "sb-bad"),
      ephemeralTarget,
      linkToExistingTmp,
      linkToDanglingTmp,
    ]) {
      assert.throws(
        () => validatedSettings({ [flag]: badPath }),
        /ephemeral temporary storage/u,
        `${flag}=${badPath}`,
      );
    }
  }

  const valid = validatedSettings({
    "switchboard-dir": dirs.switchboard,
    "tui-dir": dirs.tui,
    "tui-bin-dir": dirs.tuiBin,
    "tui-scripts-dir": dirs.tuiScripts,
    "central-root": "/durable-preview-root/central",
  });
  assert.equal(valid.switchboardDir, dirs.switchboard);
  assert.equal(valid.tuiDir, dirs.tui);
  assert.equal(valid.tuiBinDir, dirs.tuiBin);
  assert.equal(valid.tuiScriptsDir, dirs.tuiScripts);
  assert.equal(valid.centralRoot, "/durable-preview-root/central");
});
