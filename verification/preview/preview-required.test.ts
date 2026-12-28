import assert from "node:assert/strict";
import { test } from "node:test";
import type { RunCommand } from "../release/candidate-binaries.ts";
import {
  changedFilesInCheckout,
  missingRequiredChecks,
  notTestedSummary,
  requiredChecksForChanges,
} from "./preview-required.ts";

const baseline = ["two-mac-linked", "board-post-without-join", "website-loopback-smoke"];
const acp = ["claude-live-prompt", "antigravity-live-prompt"];
const codex = "codex-live-prompt";
const changes = (router: string[], tui: string[] = [], website: string[] = []) =>
  requiredChecksForChanges({ router, tui, website, tuiIncluded: tui.length > 0 });

test("website and unrelated paths keep the baseline, provider paths add their own checks", () => {
  assert.deepEqual(changes([], [], ["src/page.ts"]), baseline);
  assert.deepEqual(changes(["crates/codex-router-host-other/a", "providers.md"]), baseline);
  for (const name of ["codex-native-integration", "codex-account-adapter", "codex-router-proxy"]) {
    const router = [`crates/${name}/src/lib.rs`];
    assert.deepEqual(changes(router), [...baseline, codex]);
    assert.deepEqual(
      requiredChecksForChanges({ router, website: [], tui: [], tuiIncluded: true }),
      [...baseline, codex],
    );
  }
  for (const path of ["providers/x", "crates/acp-client-runtime/y"])
    assert.deepEqual(changes([path]), [...baseline, ...acp]);
  for (const name of [
    "codex-router-host",
    "collaboration-mcp",
    "collaboration-service",
    "collaboration-runtime",
  ])
    assert.deepEqual(changes([`crates/${name}/src/lib.rs`, "providers/x"]), [
      ...baseline,
      ...acp,
      codex,
    ]);
});

test("app and driver changes require step 4 only for Codex changes in the app", () => {
  const driver = ["verification/preview/preview-tui-driver.ts"];
  const all = [...baseline, ...Array.from({ length: 9 }, (_, index) => "app " + (index + 1))];
  const general = all.filter((id) => id !== "app 4");
  assert.deepEqual(changes(driver), general);
  assert.deepEqual(changes([], ["src/app.rs"]), general);
  assert.deepEqual(changes(driver, ["src/app.rs"]), general);
  assert.deepEqual(
    changes([], ["ui-rs/crates/agstui-native-ui/tests/integration/codex_composer.rs"]),
    all,
  );
  assert.deepEqual(changes(["crates/codex-router-proxy/src/lib.rs"], ["src/app.rs"]), [
    ...baseline,
    codex,
    ...general.slice(baseline.length),
  ]);
});

test("missing and skipped checks differ from failures that ran", () => {
  const walk = [
    { step: 4, status: "notRun" as const, title: "a new chat with Codex", observed: "skipped" },
  ];
  const rows = [
    {
      feature: "live" as const,
      subject: "Claude",
      check: acp[0] ?? "",
      status: "failed" as const,
      observed: "failed",
    },
  ];
  assert.deepEqual(missingRequiredChecks({ rows, walk }, [...acp, "app 4"]), [
    "antigravity-live-prompt",
    "app 4: a new chat with Codex",
  ]);
  assert.equal(notTestedSummary({ rows, walk }), "Not tested (1): app 4 (a new chat with Codex).");
  assert.equal(
    notTestedSummary({ rows, walk: [] }),
    "Not tested: nothing — every check in this preview ran.",
  );
});

test("the diff includes tracked work and branch changes, sorted and deduplicated", () => {
  for (const main of [true, false]) {
    const run: RunCommand = (_, command, args) => {
      assert.equal(command, "git");
      const ok = (stdout: string) => ({ status: 0, stdout, stderr: "" });
      const missing = { status: 1, stdout: "", stderr: "missing" };
      switch (args.join(" ")) {
        case "merge-base HEAD origin/main":
          return main ? ok("shared\n") : missing;
        case "rev-parse --verify --quiet origin/main":
          return missing;
        case "rev-parse HEAD~1":
          return ok("parent");
        case "diff --name-only -z HEAD":
          return ok("a b\0c\0");
        case "diff --name-only -z " + (main ? "shared" : "parent") + "...HEAD":
          return ok("z\0c\0");
        default:
          return assert.fail(args.join(" "));
      }
    };
    assert.deepEqual(changedFilesInCheckout("/repo", run), ["a b", "c", "z"]);
  }
});

test("a lone commit has no base and unexpected Git failures remain visible", () => {
  const lone: RunCommand = (_, __, args) =>
    args[0] === "rev-list"
      ? { status: 0, stdout: "1\n", stderr: "" }
      : { status: 1, stdout: "", stderr: "missing" };
  assert.deepEqual(changedFilesInCheckout("/repo", lone), []);
  assert.throws(
    () => changedFilesInCheckout("/repo", () => ({ status: 128, stdout: "", stderr: "bad repo" })),
    /bad repo/u,
  );
});
