import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { requestIdentity } from "../clients/request-identity.ts";
import { prepareMac, routerSettings } from "./preview-accounts.ts";
import {
  lockCentral,
  newCentralRoot,
  openCentralRoot,
  publishCentralRoot,
  unlockCentral,
  warmMetadata,
} from "./preview-central-root.ts";
import { manifestCheckout } from "./preview-tui.ts";
import { choosePorts } from "./preview-stack.ts";
import { serverSettings } from "./preview-central-signin.ts";
import {
  claudeProxyNodeScript,
  configureProviders,
  liveProviders,
  restoreSettings,
} from "./preview-providers.ts";
import { accountsSentinelName, protectedPorts } from "./preview-schemas.ts";

const home = mkdtempSync(join(import.meta.dirname, "provider-test-"));
after(() => rmSync(home, { recursive: true, force: true }));

test("warm settings preserve the issuer and service while Central moves", () => {
  const organizationId = requestIdentity();
  const plan = {
    stateDirectory: "/state",
    storage: "/warm",
    organizationId,
    serviceId: requestIdentity(),
    centralPort: 42001,
    signInPort: 42002,
    codexRouter: "/router",
    signInHost: "/website",
    environment: {},
  };
  const { central, signIn } = serverSettings(plan);
  assert.equal(central["root"], "/warm/central");
  assert.equal(central["ticketSigningKekFile"], "/warm/central-keys/ticket-signing.json");
  assert.equal(signIn["stateDirectory"], "/warm/sign-in/state");
  assert.equal(signIn["secretsFile"], "/warm/sign-in/secrets.json");
  assert.ok(JSON.stringify(signIn).includes(organizationId));
  const next = serverSettings({ ...plan, centralPort: 42003 });
  assert.equal(next.signIn["secretsFile"], signIn["secretsFile"]);
  for (const settings of [{ central, signIn }, next]) {
    const trust = settings.central["signIn"] as Record<string, string>;
    assert.equal(trust["issuer"], "http://127.0.0.1:42002");
    assert.equal(trust["serviceId"], plan.serviceId);
    assert.equal(settings.signIn["port"], plan.signInPort);
  }
  assert.equal(next.central["listen"], "127.0.0.1:42003");
});

test("warm port allocation excludes the issuer from all fresh ports", async () => {
  const fixed = (await choosePorts(false)).signIn;
  for (const withApp of [true, false]) {
    const ports = await choosePorts(withApp, fixed);
    const fresh = [ports.central, ...ports.proxies, ...ports.tools, ...(ports.app ?? [])];
    assert.equal(ports.signIn, fixed);
    assert.equal(new Set(fresh).size, withApp ? 7 : 5);
    assert.ok(!fresh.includes(fixed));
  }
  await assert.rejects(choosePorts(true, 19742), /protected port/u);
});

test("invalid warm metadata cannot publish a sentinel", () => {
  const metadata = {
    schemaVersion: 1 as const,
    organizationId: "invalid",
    serviceId: requestIdentity(),
    signInPort: 42002,
    ownerEmail: "owner@preview.invalid",
    stagedAtMs: 0,
    earliestActivateAtMs: 600_000,
  };
  assert.throws(() => publishCentralRoot(home, metadata));
  const valid = warmMetadata.parse({ ...metadata, organizationId: requestIdentity() });
  assert.equal(warmMetadata.safeParse({ ...valid, signInPort: undefined }).success, false);
  assert.equal(warmMetadata.safeParse({ ...valid, serviceId: undefined }).success, false);
  assert.equal(warmMetadata.safeParse({ ...valid, signInPort: 19742 }).success, false);
  assert.equal(warmMetadata.safeParse({ ...valid, serviceId: "invalid" }).success, false);
  publishCentralRoot(home, valid);
  assert.throws(() => publishCentralRoot(home, valid));
  assert.throws(() => newCentralRoot(join(home, "root")), /Git checkout|48 characters/u);
});

test("a proxy requires both options and rejects every protected port", () => {
  assert.throws(() => liveProviders({ "claude-proxy-port": "18992" }, home), /together/u);
  assert.throws(() => liveProviders({ "claude-token-file": home }, home), /together/u);
  for (const port of [...protectedPorts, 0, 65536]) {
    const options = { "claude-proxy-port": String(port), "claude-token-file": home };
    assert.throws(() => liveProviders(options, home), /port|small|big/u);
  }
});

test("production credentials and links into them are refused", () => {
  for (const name of [".codex", ".codex-router"]) {
    const folder = join(home, name);
    mkdirSync(folder, { mode: 0o700 });
    const link = join(home, name + "-alias");
    symlinkSync(folder, link);
    writeFileSync(join(folder, "token"), "example");
    const options = { "claude-proxy-port": "18992", "claude-token-file": join(link, "token") };
    assert.throws(() => liveProviders(options, home), /production/u);
    assert.throws(() => liveProviders({ "antigravity-profile-home": link }, home), /production/u);
  }
  assert.throws(() => liveProviders({ "antigravity-profile-home": home }, home), /owner/u);
  assert.throws(() => liveProviders({ "antigravity-profile-home": "." }, home), /absolute/u);
});

test("private debug profile and quoted token path stay in place", () => {
  const profile = join(home, ".codex-router-debug", "profile");
  mkdirSync(profile, { recursive: true, mode: 0o700 });
  const file = join(profile, "token's file");
  writeFileSync(file, "must never appear");
  const options = {
    "claude-proxy-port": "18992",
    "claude-token-file": file,
    "antigravity-profile-home": profile,
  };
  const providers = liveProviders(options, home);
  assert.equal(providers.profile, profile);
  assert.ok(providers.claude);
  const script = claudeProxyNodeScript(providers.claude, "/isolated", "/claude");
  assert.ok(!script.includes("must never appear"));
  assert.ok(script.includes("token'\\''s file"));
  assert.ok(script.includes("http://127.0.0.1:18992/anthropic"));
  assert.ok(script.includes("CLAUDE_CONFIG_DIR='/isolated/.claude'"));
  assert.equal(
    execFileSync("/bin/sh", ["-c", script, "proxy-node", "--version"], { encoding: "utf8" }).trim(),
    process.version,
  );
  const settings = routerSettings(false, "/work", "/wrapper", true);
  assert.match(settings, /"sdkPath": ".*@anthropic-ai\/claude-agent-sdk\/sdk\.mjs"/u);
  assert.ok(settings.includes('"executable": "/wrapper"'));
  assert.ok(settings.includes('"arguments": []'));
  assert.equal(settings.match(/"enabled": true/gu)?.length, 2);
  assert.ok(settings.includes('"/work"'));
  chmodSync(profile, 0o755);
  assert.throws(() => liveProviders(options, home), /0700/u);
});

test("exclusive Central lock survives competing starts and unrelated teardown", () => {
  lockCentral(home, "/state-a");
  assert.throws(() => lockCentral(home, "/state-b"), /EEXIST/u);
  assert.throws(() => unlockCentral(home, "/state-b"), /another preview/u);
  assert.throws(() => lockCentral(home, "/state-b"), /EEXIST/u);
  unlockCentral(home, "/state-a");
  lockCentral(home, "/state-b");
  unlockCentral(home, "/state-b");
  assert.throws(() => lockCentral(home, join(home, "nested")), /separate/u);
});

test("standalone app uses the manifest and paired checkouts must agree", () => {
  const commit = "a".repeat(40);
  writeFileSync(join(home, "manifest.json"), JSON.stringify({ commit }));
  assert.deepEqual(manifestCheckout(home), {
    directory: home,
    commit,
    dirty: false,
    note: "prebuilt signed binaries from manifest",
  });
  assert.equal(manifestCheckout(home, commit).commit, commit);
  assert.throws(() => manifestCheckout(home, "b".repeat(40)), /built from/u);
});

test("lasting settings survive an in-place provider run", () => {
  const root = join(home, "lasting");
  const router = join(root, "router-root");
  const settings = join(router, "settings.jsonc");
  const original = routerSettings(true) + "// lasting settings\n";
  mkdirSync(router, { recursive: true, mode: 0o700 });
  writeFileSync(join(root, accountsSentinelName), "");
  writeFileSync(settings, original, { mode: 0o600 });
  const plan = prepareMac({
    name: "mac-a",
    stateDirectory: home,
    lastingRoot: root,
    proxyPort: 42001,
    mcpPort: 42002,
    codexRelease: "/fixture",
  });
  configureProviders(plan, home, { claude: undefined, profile: "/profile" });
  assert.ok(readFileSync(settings, "utf8").includes(plan.folder));
  restoreSettings(home);
  assert.equal(readFileSync(settings, "utf8"), original);
});

test("newCentralRoot and openCentralRoot reject ephemeral temporary roots and symlinks into them", () => {
  const suffix = requestIdentity().slice(-8);
  const linkToTmp = join(home, "central-link-tmp");
  const danglingLink = join(home, "central-dangling-tmp");
  symlinkSync("/private/tmp", linkToTmp);
  symlinkSync(`/private/tmp/sb-c-dangling-${suffix}`, danglingLink);

  const ephemeralTargets = [
    `/tmp/sb-c-${suffix}`,
    `/private/tmp/sb-c-${suffix}`,
    `/var/tmp/sb-c-${suffix}`,
    `/private/var/tmp/sb-c-${suffix}`,
    join(linkToTmp, `sb-c-${suffix}`),
    danglingLink,
  ];

  for (const target of ephemeralTargets) {
    assert.throws(() => newCentralRoot(target), /ephemeral temporary storage/u, target);
    assert.throws(() => openCentralRoot(target), /ephemeral temporary storage/u, target);
    assert.ok(!existsSync(target), `no directory created at ${target}`);
  }
});
