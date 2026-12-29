import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  validateFlakeQuarantine,
  buildNextestIncludeFilter,
  buildNextestExcludeFilter,
} from "./validate-flake-quarantine.ts";

const entry = {
  id: "abc",
  crate: "router",
  test: "suite::Case_1",
  reason: "  flaky connection  ",
  issueUrl: "https://github.com/agentswitchboard/agent-collaboration/issues/123",
  approvedByLead: "  Ada  ",
  addedAt: "2026-12-01T00:00:00Z",
  expiresAt: "2026-12-15T00:00:00.000Z",
};
const now = Date.parse(entry.expiresAt);
const another = {
  ...entry,
  id: "xyz",
  crate: "alpha",
  issueUrl: "https://linear.app/team-name/issue/CI-12",
};
function validate(...entries: unknown[]) {
  return validateFlakeQuarantine({ version: 1, entries }, now);
}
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
    "(package(=alpha) & test(=suite::Case_1)) | (package(=router) & test(=suite::Case_1))";
  assert.equal(buildNextestIncludeFilter(validate(entry, another)), include);
  assert.equal(buildNextestExcludeFilter(validate(another, entry)), "not(" + include + ")");
  assert.equal(buildNextestIncludeFilter([]), "");
  assert.equal(buildNextestExcludeFilter([]), "");
});
test("CLI reads the checked-in quarantine and refuses the wrong file", () => {
  const cli = fileURLToPath(new URL("./validate-flake-quarantine.ts", import.meta.url));
  const result = spawnSync(process.execPath, [cli], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(spawnSync(process.execPath, [cli, "--file", cli]).status, 1);
});
