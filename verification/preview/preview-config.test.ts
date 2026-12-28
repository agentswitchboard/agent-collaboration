import assert from "node:assert/strict";
import { join } from "node:path";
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
