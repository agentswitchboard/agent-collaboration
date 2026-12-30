import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import {
  validateFlakeQuarantine,
  buildNextestIncludeFilter,
  buildNextestExcludeFilter,
} from "./validate-flake-quarantine.ts";

const entry = {
  id: "abc",
  crate: "agent-session-tui",
  test: "suite::Case_1",
  reason: "  flaky connection  ",
  cause: "  intermittent network congestion  ",
  issueUrl: "https://github.com/agentswitchboard/agent-collaboration/issues/123",
  approvedByLead: "  Ada  ",
  addedAt: "2026-12-01T00:00:00Z",
  expiresAt: "2026-12-15T00:00:00.000Z",
};
const now = Date.parse(entry.expiresAt);
const another = {
  ...entry,
  id: "xyz",
  crate: "agent-collaboration-tui",
  issueUrl: "https://linear.app/team-name/issue/CI-12",
};
function validate(...entries: unknown[]) {
  return validateFlakeQuarantine({ version: 1, entries }, now);
}
test("quarantine begins at addedAt and requires a finite clock", () => {
  const raw = { version: 1, entries: [entry] };
  const start = Date.parse(entry.addedAt);
  assert.equal(validateFlakeQuarantine(raw, start).length, 1);
  assert.throws(() => validateFlakeQuarantine(raw, start - 1), /addedAt is in the future/);
  for (const invalid of [NaN, Infinity, -Infinity])
    assert.throws(() => validateFlakeQuarantine(raw, invalid), /Invalid quarantine clock/);
});

test("UI flakes need a cause or an explicit investigation statement", () => {
  const ui = {
    ...entry,
    crate: "agent-router-quota-tui",
    test: "ui::layout::tests::panel_width_wraps_cleanly",
  };
  assert.equal(validate(ui)[0]?.cause, "intermittent network congestion");
  const cause = "cause unknown, being looked at";
  assert.equal(validate({ ...ui, cause })[0]?.cause, cause);
  const missing: Partial<typeof ui> = { ...ui };
  delete missing.cause;
  assert.throws(() => validate(missing), /cause/);
  for (const bad of ["", " 123456789 ", "x".repeat(301)])
    assert.throws(() => validate({ ...ui, cause: bad }), /cause/);
});

test("protected crates reject even harmless test names", () => {
  for (const crate of [
    "switchboard-local-peer-auth",
    "switchboard-outbound-tls",
    "switchboard-approval-holder",
    "codex-router-auth",
    "codex-router-proxy",
    "codex-router-cli",
    "fleet-store-sqlx",
    "central-storage",
    "sqlx-durable-object",
    "provider-session-machines",
    "future-security-crate",
    "future-layout-tui",
    "fleet-approvals",
    "fleet-mail",
    "fleet-signin",
    "fleet-actor-identity",
    "fleet-machine-login",
    "fleet-storage-schema",
    "codex-router-secret-store",
    "switchboard-credentials-store",
    "switchboard-machine-core-store",
    "switchboard-account-store",
    "switchboard-session-store",
    "switchboard-session-log",
    "codex-router-state",
    "workspace-architecture-check",
    "switchboard-central-link",
    "central-person-link-client",
  ])
    assert.throws(() => validate({ ...entry, crate }), /cannot be quarantined/, crate);
});

test("inflected invariant names stay blocking even in eligible TUI crates", () => {
  for (const name of [
    "authentication_fails_closed",
    "session_cancels_active_turn",
    "turn_stopped_cleanly",
    "task_interrupted",
    "delivery_receipts_preserved",
    "token_revoked",
    "authorized_caller",
    "permissions_enforced",
    "persisted_state_reloads",
    "ui::rejects_untrusted_input",
    "ui::lost_messages",
    "ui::message-deliveries",
    "ui::ML.KEM",
    "ui::WEBCRYPTO",
    "ui::reopened_after_corruption",
  ])
    assert.throws(() => validate({ ...entry, test: name }), /cannot be quarantined/, name);
});

for (const segment of [
  "refuses",
  "refusing",
  "deny",
  "denies",
  "denying",
  "denial",
  "denials",
  "fails_closed",
  "failed_closed",
  "failing_closed",
]) {
  test(`eligible TUI tests containing ${segment} cannot be quarantined`, (): void => {
    const name = `ui::panel_${segment}_input`;
    assert.throws(() => validate({ ...entry, test: name }), /protects a core invariant/);
  });
}

test("benign TUI cases can still mention failures and closed panels separately", (): void => {
  for (const name of ["ui::render_failed", "ui::failing_layout", "ui::panel_closed"]) {
    assert.equal(validate({ ...entry, test: name })[0]?.test, name);
  }
});

test("protected segments match across separators and case without blocking substrings", () => {
  for (const segment of [
    "lost_message",
    "message_loss",
    "message_delivery",
    "message_settlement",
    "outbox",
    "mail",
    "receipt",
    "durable",
    "interrupt",
    "stop",
    "cancel",
    "abort",
    "revoke",
    "revocation",
    "approval",
    "approvals",
    "auth",
    "authorize",
    "authorization",
    "signin",
    "sign_in",
    "passkey",
    "webauthn",
    "dpop",
    "keychain",
    "secret",
    "custody",
    "mldsa",
    "ml_dsa",
    "pq2",
    "tls",
    "pin",
    "refusal",
    "refuse",
    "refused",
    "denied",
    "unauthorized",
    "fail_closed",
    "security",
    "permission",
    "boundary",
    "boundaries",
    "migration",
    "migrations",
    "upgrade",
    "upgrades",
    "rollback",
    "schema",
    "corrupt",
    "recovery",
    "reopen",
    "persist",
  ]) {
    const name = "ui::" + segment.toUpperCase() + "_test";
    assert.throws(() => validate({ ...entry, test: name }), /cannot be quarantined/, name);
  }
  for (const name of ["ui.message-delivery", "test-sign::in.layout", "ML.dsa", "stop", "ui::auth"])
    assert.throws(() => validate({ ...entry, test: name }), /cannot be quarantined/, name);
  assert.throws(() => validate({ ...entry, test: "ui/auth" }));
  assert.equal(validate({ ...entry, test: "ui::spinning_mailbox_author_label" }).length, 1);
});

test("the quota reset fail-closed contract cannot be quarantined", () => {
  const crate = "agent-router-quota-tui";
  const testName = "reset_mode_key_contract_is_fail_closed_and_committing_disables_exit";
  assert.throws(() => validate({ ...entry, crate, test: testName }), /cannot be quarantined/);
  assert.equal(validate({ ...entry, crate, test: "reset_mode_key_layout" }).length, 1);
});

test("the 14 day window and expiry are inclusive to the millisecond", () => {
  const [valid] = validate(entry);
  assert.equal(valid?.reason, "flaky connection");
  assert.equal(valid?.approvedByLead, "Ada");
  assert.throws(() => validate({ ...entry, expiresAt: "2026-12-15T00:00:00.001Z" }), /14 days/);
  assert.throws(
    () => validateFlakeQuarantine({ version: 1, entries: [entry] }, now + 1),
    /Expired/,
  );
  for (const addedAt of [entry.expiresAt, "2026-12-16T00:00:00Z"])
    assert.throws(() => validate({ ...entry, addedAt }), /14 days/);
  for (const expiresAt of [
    "2026-02-30T00:00:00Z",
    "2026-12-14T24:00:00Z",
    "2026-12-15T00:00:00+00:00",
    "2026-12-15",
    "2026-12-15T00:00:60Z",
  ])
    assert.throws(
      () =>
        validateFlakeQuarantine(
          { version: 1, entries: [{ ...entry, addedAt: "2026-02-28T00:00:00Z", expiresAt }] },
          0,
        ),
      /expiresAt/,
    );
});
test("unknown fields, invalid approval, unsafe filters and duplicate entries fail closed", () => {
  for (const raw of [
    null,
    { version: 2, entries: [] },
    { version: 1, entries: [], other: true },
    { version: 1 },
  ])
    assert.throws(() => validateFlakeQuarantine(raw, now));
  for (const bad of [
    { other: true },
    { reason: " too short " },
    { reason: "a".repeat(301) },
    { approvedByLead: " a " },
    { approvedByLead: "a".repeat(121) },
    { issueUrl: "https://github.com/other/repo/issues/1" },
    { id: "ab" },
    { id: "a".repeat(65) },
    { crate: "-abc" },
    { crate: "a".repeat(65) },
    { test: "a".repeat(257) },
    ...["", "x | all()", "x&y", "x)", "x\n", "x$", "x*", "x;"].map((test) => ({ test })),
  ])
    assert.throws(() => validate({ ...entry, ...bad }));
  assert.throws(() => validate(entry, { ...another, id: entry.id }), /Duplicate quarantine id/);
  assert.throws(() => validate(entry, { ...entry, id: "new" }), /Duplicate quarantine test/);
});
test("exact filters sort package and test pairs independently of file order", () => {
  const include =
    "(package(=agent-collaboration-tui) & test(=suite::Case_1)) | (package(=agent-session-tui) & test(=suite::Case_1))";
  assert.equal(buildNextestIncludeFilter(validate(entry, another)), include);
  assert.equal(buildNextestExcludeFilter(validate(another, entry)), "not (" + include + ")");
  assert.equal(buildNextestIncludeFilter([]), "");
  assert.equal(buildNextestExcludeFilter([]), "");
});
test("the checked-in quarantine validates when its latest entry starts", () => {
  const raw: unknown = JSON.parse(
    readFileSync(new URL("./flake-quarantine.json", import.meta.url), "utf8"),
  );
  const { entries } = z.object({ entries: z.array(z.object({ addedAt: z.string() })) }).parse(raw);
  const latest = entries.length ? Math.max(...entries.map((item) => Date.parse(item.addedAt))) : 0;
  assert.equal(validateFlakeQuarantine(raw, latest).length, entries.length);
});

test("CLI reads the checked-in quarantine and refuses the wrong file", () => {
  const cli = fileURLToPath(new URL("./validate-flake-quarantine.ts", import.meta.url));
  const result = spawnSync(process.execPath, [cli], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(spawnSync(process.execPath, [cli, "--file", cli]).status, 1);
});
