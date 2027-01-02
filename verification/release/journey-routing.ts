import { isDeepStrictEqual } from "node:util";
import { parse } from "smol-toml";
import { z } from "zod";
import { featureNameSchema, type FeatureName } from "../observations/features/report.ts";
import {
  switchboardFeatureNameSchema,
  type SwitchboardFeatureName,
  versionSchema,
} from "./release-schemas.ts";

// Directory names, including both roots. The metadata tests follow normal edges transitively.
export const centralCrates = new Set([
  "agent-automation",
  "approval-request-protocol",
  "central-engine-model",
  "central-link-call-composition",
  "central-link-protocol",
  "central-person-link",
  "central-storage",
  "collaboration-central-cloudflare",
  "collaboration-central-conformance",
  "collaboration-central-core",
  "collaboration-central-tokio",
  "collaboration-mail-protocol",
  "fleet-actor-identity",
  "fleet-approvals",
  "fleet-contracts",
  "fleet-engine",
  "fleet-identity-protocol",
  "fleet-lent-transaction",
  "fleet-machine-login",
  "fleet-mail",
  "fleet-notices",
  "fleet-request-log",
  "fleet-rpc",
  "fleet-runtime",
  "fleet-runtime-ports",
  "fleet-schedules",
  "fleet-signin",
  "fleet-storage-schema",
  "fleet-store-sqlx",
  "fleet-timer-policy",
  "fleet-wakes",
  "fleet-workspace-access",
  "fleet-workspace-directory",
  "fleet-workspace-service",
  "message-board",
  "router-clock",
  "sqlx-durable-object",
  "sqlx-durable-object-core",
  "state-machine-core",
  "switchboard-outbound-tls",
  "switchboard-session-calls",
  "switchboard-session-payloads",
  "switchboard-session-ports",
  "workspace-capability-ticket",
  "workspace-ids",
  "workspace-model",
  "workspace-rules",
]);
const otherCrates = new Set([
  "acp-client-runtime",
  "acp-provider-adapters",
  "agent-collaboration-tui",
  "agent-collaboration",
  "agent-router-quota-tui",
  "agent-session-inventory",
  "agent-session-tui",
  "antigravity-account-adapter",
  "central-engine-test-support",
  "central-link-client",
  "central-person-link-client",
  "central-tool-port",
  "claude-account-adapter",
  "claude-code-peer-messaging",
  "claude-sdk-harness",
  "codex-account-adapter",
  "codex-acp-adapter",
  "codex-app-server-harness",
  "codex-native-integration",
  "codex-router-antigravity-pool",
  "codex-router-auth",
  "codex-router-cli",
  "codex-router-core",
  "codex-router-debug-hosts",
  "codex-router-host",
  "codex-router-proxy",
  "codex-router-quota-reset-test-harness",
  "codex-router-quota-service",
  "codex-router-quota",
  "codex-router-secret-store",
  "codex-router-selection",
  "codex-router-state",
  "codex-router-test-support",
  "collaboration-client",
  "collaboration-contracts",
  "collaboration-mcp",
  "collaboration-protocol",
  "collaboration-runtime",
  "collaboration-service",
  "cursor-account-adapter",
  "fleet-runtime-test-support",
  "grok-account-adapter",
  "interactive-session-token-file",
  "log-capture-test-support",
  "node-test-fixture",
  "outbound-tls-peer-test-support",
  "owned-process-test-support",
  "provider-session-machines",
  "reach-test-support",
  "session-event-model",
  "sqlite-storage-maintenance",
  "switchboard-account-contracts",
  "switchboard-account-controller",
  "switchboard-account-machines",
  "switchboard-account-store",
  "switchboard-agent-skill",
  "switchboard-approval-custody",
  "switchboard-approval-holder",
  "switchboard-approval-ports",
  "switchboard-central-link-test",
  "switchboard-central-link",
  "switchboard-coordination-ports",
  "switchboard-credential-custody",
  "switchboard-credentials-store",
  "switchboard-harness-approval-custody",
  "switchboard-harness-baseline",
  "switchboard-harness-contracts",
  "switchboard-harness-controller",
  "switchboard-harness-setup",
  "switchboard-harness-shared-mechanics",
  "switchboard-link-lease",
  "switchboard-local-peer-auth",
  "switchboard-machine-core-store",
  "switchboard-machine-enrollment-store",
  "switchboard-machine-enrollment",
  "switchboard-message-custody",
  "switchboard-message-system",
  "switchboard-rex-delivery",
  "switchboard-router-broker",
  "switchboard-run-gate",
  "switchboard-session-account-switch",
  "switchboard-session-command-service",
  "switchboard-session-events",
  "switchboard-session-log",
  "switchboard-session-read-service",
  "switchboard-session-read-version",
  "switchboard-session-registration",
  "switchboard-session-store-contracts",
  "switchboard-session-store",
  "switchboard-ticket-authority",
  "switchboard-workspace-ports",
  "tailnet-verification-host",
  "ui-preference-store",
  "vendor-protocol",
  "workspace-architecture-check",
]);
export const signInPackages = new Set([
  "sign-in-host-cloudflare",
  "sign-in-host-node",
  "tool-host-node",
  "sign-in-core",
  "sign-in-platform-web",
  "agent-portal-sdk",
  "tool-access",
  "tool-engine",
  "tool-host-core",
  "tool-vault-core",
  "switchboard-auth-ui",
  "switchboard-genui",
  "switchboard-ui",
  "oauth-broker-contracts",
]);

interface Route<TFeature> {
  readonly kind: "product" | "nonProduct" | "versionBumpOnly" | "unknown";
  readonly features: readonly TFeature[];
  readonly parity: boolean;
}
const nonProduct = { kind: "nonProduct", features: [], parity: false } as const;
function all<TFeature>(
  features: readonly TFeature[],
  kind: "unknown" | "product" = "product",
): Route<TFeature> {
  return { kind, features, parity: true };
}
const sharedNonProduct =
  /^(?:\.agents|\.claude|\.config|\.github|docs|tests|verification|tmp|review|prototypes|architecture)(?:\/|$)|^[^/]+\.md$|^\.gitignore$/u;
const routerRules: readonly [RegExp, FeatureName[]][] = [
  [/admission|mcp|skill|tool|agent-collaboration|protocol/u, ["tools"]],
  [
    /session|acp|provider|harness|account|adapter|machine|central-link|peer|enrollment|proxy|setting|delegate/u,
    ["sessions", "tools"],
  ],
  [/approv|permission|mode[_-]|request|custody|harness/u, ["approvals"]],
  [/automation|wake|schedul|timer|clock|alarm|delivery|idle|deadline/u, ["time"]],
  [/board|post|thread|search|workspace|message|mail|inbox|notice/u, ["board", "tools"]],
  [
    /store|storage|persist|sqlite|sqlx|schema|inventory|migration|session-log|router-state/u,
    ["upgrade"],
  ],
];
function matches<TFeature>(path: string, rules: readonly [RegExp, TFeature[]][]): TFeature[] {
  return [...new Set(rules.flatMap(([pattern, features]) => (pattern.test(path) ? features : [])))];
}

export function routerRoute(path: string, versionBumpOnly = false): Route<FeatureName> {
  const every = featureNameSchema.options;
  if (path === "Cargo.toml" || path === "Cargo.lock") {
    return versionBumpOnly ? { kind: "versionBumpOnly", features: [], parity: false } : all(every);
  }
  if (/^(?:agent-skills\/.*\.md|docs\/agent-guidance\/.*)$/u.test(path))
    return { kind: "product", features: ["tools"], parity: false };
  if (/(?:^|\/)(?:Cargo\.toml|Cargo\.lock|migrations\/.*|.*\.sql)$/u.test(path)) return all(every);
  if (path.startsWith("crates/")) {
    const crate = path.split("/")[1] ?? "";
    const parity = centralCrates.has(crate);
    if (!parity && !otherCrates.has(crate)) return all(every, "unknown");
    const features = matches(path, routerRules);
    // Composition crates can change any journey even if the filename suggests just one.
    if (
      /^(?:collaboration-(?:central-|runtime|service|client|mcp)|codex-router-(?:cli|host|core)|fleet-(?:engine|runtime)|central-engine-model)/u.test(
        crate,
      ) ||
      !features.length
    )
      return { kind: "product", features: every, parity };
    return { kind: "product", features, parity };
  }
  if (/^(?:providers\/claude-(?:acp|sdk)|protocol-schemas\/acp-protocol)\//u.test(path))
    return { kind: "product", features: ["tools", "sessions", "approvals"], parity: false };
  if (
    /^scripts\/(?:verification|tests|one-off|proof-tools|tooling)\//u.test(path) ||
    /^scripts\/(?:sync-debug-sqlite|proof-matrix)\.sh$/u.test(path)
  )
    return nonProduct;
  if (
    /^(?:\.cargo\/config\.toml|rust-toolchain\.toml|scripts\/cargo_(?:debug_signing|linux_test)_runner\.sh)$/u.test(
      path,
    )
  )
    return all(every);
  if (/^(?:agent-skills|packages|scripts|providers)\//u.test(path)) return all(every, "unknown");
  if (
    sharedNonProduct.test(path) ||
    /^(?:assets\/branding\/|\.sqlx\/|\.cargo\/audit\.toml$|(?:clippy|deny|rustfmt)\.toml$|protocol-schemas\/schema-packaging\.md$)/u.test(
      path,
    )
  )
    return nonProduct;
  return all(every, "unknown");
}

const switchboardRules: readonly [RegExp, SwitchboardFeatureName[]][] = [
  [
    /^packages\/(?:sign-in-host-[^/]+|sign-in-platform-web|switchboard-auth-ui|sign-in-owner-cli)\/|^packages\/sign-in-core\/src\/(?:better-auth\/|passkey|cli)/u,
    ["sign-in"],
  ],
  [
    /^packages\/(?:app-host-cloudflare|switchboard-ui)\/|^packages\/sign-in-core\/src\/pages\/(?:shell|navigation|assets)/u,
    ["sign-in", "approvals"],
  ],
  [
    /^packages\/(?:oauth-approval-ui|tool-access-ui)\/|\/(?:person-link|central-link)\/|\/pages\/islands\/[^/]*approval/iu,
    ["approvals"],
  ],
  [/\/pages\/islands\/[^/]*(?:people|organization)|\/organizations\//iu, ["people"]],
  [/\/pages\/islands\/[^/]*machine|\/machine-login\/|\/src\/device/iu, ["machines"]],
  [/\/pages\/islands\/[^/]*(?:board|workspace|inbox)/iu, ["boards"]],
  [/^packages\/composer-proxy\/|\/pages\/islands\/agent-surface\//u, ["assistant"]],
];
export function touchesRouter(path: string): boolean {
  return /^packages\/.*(?:person-link|machine-login|central-link)/iu.test(path);
}
export function switchboardRoute(path: string): Route<SwitchboardFeatureName> {
  const every = switchboardFeatureNameSchema.options;
  if (
    /(?:^|\/)(?:drizzle\/.*|migrations\/.*|.*\.sql|package\.json|pnpm-lock\.yaml|pnpm-workspace.yaml)$/u.test(
      path,
    )
  )
    return all(every);
  if (path.startsWith("packages/")) {
    const features = matches(path, switchboardRules);
    if (!features.length) return all(every, "unknown");
    return { kind: "product", features, parity: signInPackages.has(path.split("/")[1] ?? "") };
  }
  if (
    sharedNonProduct.test(path) ||
    /^(?:scripts\/|\.cursor\/|LICENSE|\.dockerignore$|\.env\.example$|\.node-version$|\.ox(?:fmt|lint)rc\.json$|mise\.toml$|tsconfig[^/]*\.json$|vitest\.(?:config|setup)\.ts$)/u.test(
      path,
    )
  )
    return nonProduct;
  return all(every, "unknown");
}

export function parsePrBody(body: string): {
  ticket: string | null;
  journeysTouched: string | null;
} {
  const lines = body
    .replaceAll(/<!--[\s\S]*?(?:-->|$)/gu, "")
    .split(/\r?\n/u)
    .map((line) => line.replaceAll("**", "").trim())
    .filter(Boolean);
  const field = (pattern: RegExp): string | null => {
    const index = lines.findIndex((line) => pattern.test(line));
    if (index < 0) return null;
    const inline = lines[index]?.replace(pattern, "").trim();
    if (inline) return inline;
    const next = lines[index + 1];
    return !next || /^(?:#\s|##|---|[^:]+:)/u.test(next) ? null : next;
  };
  return {
    ticket: field(/^ticket\s*\/\s*deliverable\s*:/iu),
    journeysTouched: field(/^journeys touched\s*:/iu),
  };
}

const workspaceManifest = z.looseObject({
  workspace: z.looseObject({ package: z.looseObject({ version: versionSchema }) }),
});
const lockfile = z.looseObject({
  package: z.array(
    z.looseObject({ name: z.string(), version: z.string(), source: z.string().optional() }),
  ),
});
export interface VersionChange {
  readonly before: string;
  readonly after: string;
}
export function workspaceBump(before: string, after: string): VersionChange | undefined {
  const oldManifest = workspaceManifest.safeParse(parse(before));
  const newManifest = workspaceManifest.safeParse(parse(after));
  if (!oldManifest.success || !newManifest.success) return undefined;
  const versions = {
    before: oldManifest.data.workspace.package.version,
    after: newManifest.data.workspace.package.version,
  };
  oldManifest.data.workspace.package.version = versions.after;
  // Local workspace pins move with the workspace version. Registry pins must stay identical.
  const deps = z
    .record(z.string(), z.unknown())
    .parse(oldManifest.data.workspace.dependencies ?? {});
  for (const value of Object.values(deps)) {
    if (
      typeof value === "object" &&
      value !== null &&
      "path" in value &&
      typeof value.path === "string" &&
      value.path.startsWith("crates/") &&
      "version" in value &&
      value.version === versions.before
    )
      value.version = versions.after;
  }
  return versions.before !== versions.after && isDeepStrictEqual(oldManifest.data, newManifest.data)
    ? versions
    : undefined;
}
export function lockBumpOnly(before: string, after: string, versions: VersionChange): boolean {
  const previous = lockfile.safeParse(parse(before));
  const current = lockfile.safeParse(parse(after));
  if (!previous.success || !current.success) return false;
  let count = 0;
  for (const pkg of previous.data.package) {
    if (pkg.source === undefined && pkg.version === versions.before) {
      pkg.version = versions.after;
      count++;
    }
  }
  return count > 0 && isDeepStrictEqual(previous.data, current.data);
}
