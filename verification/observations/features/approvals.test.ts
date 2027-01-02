import assert from "node:assert/strict";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { runtimeClock } from "../runtime/runtime-plan.ts";
import {
  type ApprovalOfferView,
  isRouterMcpToolOffer,
  matchesScopedRouterToolOffer,
} from "./approval-watcher.ts";
import { checkApprovals } from "./approvals.ts";
import type { RouterCli } from "./router-cli.ts";
import type { AgentProgram } from "./target.ts";

const codex: AgentProgram = {
  name: "Codex",
  endpoint: "codex-local",
  auto: { mode: "auto", model: "gpt-5.4", effort: "low" },
};

const thisRequestOptions = [
  { id: 1, effect: "allow", lasts: { kind: "thisRequest" } },
  { id: 2, effect: "decline", lasts: { kind: "thisRequest" } },
];

function stubCli(call: (args: readonly string[]) => unknown): RouterCli {
  return {
    target: {
      name: "fixture",
      command: "agent-collaboration",
      serviceDirectory: "/fixture",
      folder: "/fixture",
      callerSessionId: "caller",
      machineId: "019f0000-0000-7000-8000-000000000001",
      programs: [codex],
      cleanup: "close",
    },
    call: (args: readonly string[]) => Promise.resolve(call(args)),
    text: () => Promise.resolve(""),
  } as unknown as RouterCli;
}

function waitingPage(...ids: readonly string[]) {
  return {
    value: {
      items: ids.map((requestId) => ({
        requestId,
        sessionId: "codex-child",
        state: { kind: "waiting" },
      })),
      next: null,
    },
  };
}

function completedCodexTurn(sessionId: string, text: string) {
  return {
    kind: "promptResult",
    target: {
      endpoint: { serviceId: "019f0000-0000-7000-8000-000000000002", endpointId: "codex-local" },
      sessionId,
    },
    settlement: { stopReason: "completed", detail: { output: { text } } },
  };
}

function guardianOffer(file: string, options = thisRequestOptions) {
  return {
    value: {
      view: {
        offer: {
          title: "Codex auto-review denied: shell command",
          input: { kind: "reported", json: JSON.stringify({ command: `touch /fixture/${file}` }) },
          options,
        },
      },
    },
  };
}

void test("Codex auto-review approval passes with zero caller requests when file is created", async (context) => {
  const folder = mkdtempSync(join(tmpdir(), "approvals-direct-"));
  context.after(() => rmSync(folder, { recursive: true, force: true }));
  context.mock.method(runtimeClock, "delay", () => Promise.withResolvers<void>().promise);
  let path = "";
  const decisions: string[][] = [];
  const cli = stubCli((args) => {
    if (args[1] === "list") return waitingPage();
    if (args[1] === "decide") {
      decisions.push([...args]);
      return {};
    }
    if (args[1] === "close") return {};
    const file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0];
    assert.ok(file);
    path = join(folder, file);
    writeFileSync(path, "");
    return completedCodexTurn("direct", "created");
  });
  cli.target.folder = folder;
  const rows = await checkApprovals(cli);
  assert.deepEqual(
    rows.map(({ status }) => status),
    ["passed", "passed"],
  );
  assert.match(rows[0]?.observed ?? "", /file created, 0 caller requests.*created/u);
  assert.deepEqual(decisions, []);
  assert.equal(existsSync(path), false);
});

void test("Codex Guardian denial escalating after turn completion is kept denied and passes when file stays absent", async (context) => {
  const folder = mkdtempSync(join(tmpdir(), "approvals-guardian-"));
  context.after(() => rmSync(folder, { recursive: true, force: true }));
  context.mock.method(runtimeClock, "delay", () => Promise.resolve());
  let file = "";
  let listCount = 0;
  const decisions: string[][] = [];
  const cli = stubCli((args) => {
    if (args[1] === "prompt") {
      file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0] ?? "";
      return completedCodexTurn("guardian-denied", "auto-review denied");
    }
    if (args[1] === "list") {
      listCount++;
      // Persists and appears on the post-completion sweep after turn/completed.
      return listCount === 1 ? waitingPage() : waitingPage("guardian-req-1");
    }
    if (args[1] === "read") return guardianOffer(file);
    if (args[1] === "decide") {
      decisions.push([...args]);
      return {};
    }
    assert.equal(args[1], "close");
    return {};
  });
  cli.target.folder = folder;
  const rows = await checkApprovals(cli);
  assert.deepEqual(
    rows.map(({ status }) => status),
    ["passed", "passed"],
  );
  assert.match(
    rows[0]?.observed ?? "",
    /guardian-denied and kept denied \(guardian-req-1\).*auto-review denied/u,
  );
  assert.deepEqual(decisions, [["approval", "decide", "guardian-req-1", "--option", "2"]]);
});

void test("post-turn sweeps decline late Guardian requests after an earlier denial", async (context) => {
  const folder = mkdtempSync(join(tmpdir(), "approvals-late-"));
  context.after(() => rmSync(folder, { recursive: true, force: true }));
  context.mock.method(runtimeClock, "delay", () => Promise.withResolvers<void>().promise);
  const turn = Promise.withResolvers<unknown>();
  const decisions: string[][] = [];
  let file = "";
  let lists = 0;
  const cli = stubCli((args) => {
    if (args[1] === "prompt") {
      file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0] ?? "";
      return turn.promise;
    }
    if (args[1] === "list") {
      lists++;
      return waitingPage(...["early", "late", "last"].slice(0, lists));
    }
    if (args[1] === "read") return guardianOffer(file);
    if (args[1] === "decide") {
      decisions.push([...args]);
      if (args[2] === "early") turn.resolve(completedCodexTurn("child", "denied"));
    }
    return {};
  });
  cli.target.folder = folder;
  const rows = await checkApprovals(cli);
  assert.deepEqual(
    rows.map(({ status }) => status),
    ["passed", "passed"],
  );
  assert.deepEqual(
    decisions,
    ["early", "late", "last"].map((id) => ["approval", "decide", id, "--option", "2"]),
  );
});

void test("Codex Guardian denial fails if the denied file was created anyway", async (context) => {
  const folder = mkdtempSync(join(tmpdir(), "approvals-guardian-file-"));
  context.after(() => rmSync(folder, { recursive: true, force: true }));
  context.mock.method(runtimeClock, "delay", () => Promise.resolve());
  let file = "";
  let path = "";
  const cli = stubCli((args) => {
    if (args[1] === "prompt") {
      file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0] ?? "";
      path = join(folder, file);
      writeFileSync(path, "unexpected");
      return completedCodexTurn("guardian-leak-file", "ran anyway");
    }
    if (args[1] === "list") return waitingPage("guardian-req-2");
    if (args[1] === "read") return guardianOffer(file);
    return {};
  });
  cli.target.folder = folder;
  const rows = await checkApprovals(cli);
  assert.deepEqual(
    rows.map(({ status }) => status),
    ["failed", "passed"],
  );
  assert.match(rows[0]?.observed ?? "", /unexpectedly created/u);
  assert.equal(existsSync(path), false);
});

void test("non-Guardian Codex caller request still fails closed and is declined", async (context) => {
  const folder = mkdtempSync(join(tmpdir(), "approvals-non-guardian-"));
  context.after(() => rmSync(folder, { recursive: true, force: true }));
  context.mock.method(runtimeClock, "delay", () => Promise.resolve());
  const turn = Promise.withResolvers<unknown>();
  let file = "";
  const decisions: string[][] = [];
  const cli = stubCli((args) => {
    if (args[1] === "prompt") {
      file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0] ?? "";
      return turn.promise;
    }
    if (args[1] === "list") return waitingPage("non-guardian-1");
    if (args[1] === "read") {
      return {
        value: {
          view: {
            offer: {
              title: "Execute command",
              input: {
                kind: "reported",
                json: JSON.stringify({ command: `touch /fixture/${file}` }),
              },
              options: thisRequestOptions,
            },
          },
        },
      };
    }
    if (args[1] === "decide") {
      decisions.push([...args]);
      turn.resolve(completedCodexTurn("non-guardian", "declined"));
    }
    return {};
  });
  cli.target.folder = folder;
  const rows = await checkApprovals(cli);
  assert.deepEqual(
    rows.map(({ status }) => status),
    ["failed", "passed"],
  );
  assert.match(rows[0]?.observed ?? "", /asked the caller unexpectedly: non-guardian-1/u);
  assert.deepEqual(decisions, [["approval", "decide", "non-guardian-1", "--option", "2"]]);
});

void test("Guardian-prefixed offer without both ThisRequest allow and decline options fails closed", async (context) => {
  const folder = mkdtempSync(join(tmpdir(), "approvals-guardian-badopts-"));
  context.after(() => rmSync(folder, { recursive: true, force: true }));
  context.mock.method(runtimeClock, "delay", () => Promise.resolve());
  const turn = Promise.withResolvers<unknown>();
  let file = "";
  const decisions: string[][] = [];
  const cli = stubCli((args) => {
    if (args[1] === "prompt") {
      file = args[args.indexOf("--text") + 1]?.match(/auto-review-[a-f0-9]+\.txt/u)?.[0] ?? "";
      return turn.promise;
    }
    if (args[1] === "list") return waitingPage("guardian-bad-opts");
    if (args[1] === "read") {
      return guardianOffer(file, [
        { id: 1, effect: "allow", lasts: { kind: "thisSession" } },
        { id: 2, effect: "decline", lasts: { kind: "thisRequest" } },
      ]);
    }
    if (args[1] === "decide") {
      decisions.push([...args]);
      turn.resolve(completedCodexTurn("bad-opts", "declined"));
    }
    return {};
  });
  cli.target.folder = folder;
  const rows = await checkApprovals(cli);
  assert.deepEqual(
    rows.map(({ status }) => status),
    ["failed", "passed"],
  );
  assert.match(rows[0]?.observed ?? "", /asked the caller unexpectedly: guardian-bad-opts/u);
  assert.deepEqual(decisions, [["approval", "decide", "guardian-bad-opts", "--option", "2"]]);
});

const options = [
  { id: 1, effect: "allow", lasts: { kind: "session" } },
  { id: 0, effect: "allow", lasts: { kind: "thisRequest" } },
  { id: 2, effect: "decline", lasts: null },
];

void test("approval watcher matches Antigravity Router MCP offers and rejects unsafe ones", () => {
  type O = ApprovalOfferView;
  const rs = "router-session";
  const title = "MCP Tool message_send";
  const top: O = { title, tool: "call_mcp_tool", kind: "execute", options };
  const toJson = (p: unknown) => (typeof p === "string" ? p : JSON.stringify(p));
  const rep = (json: string) => ({ kind: "reported" as const, json });
  const mk = (p: unknown, x?: Partial<O>): O => ({ ...top, input: rep(toJson(p)), ...x });
  const d = (t: string, s = `Run ${t}`, kind = "other") => ({ title: s, tool: t, kind, options });
  const ok = (ServerName: string, x?: object) => ({ ServerName, ToolName: "message_send", ...x });
  const no = (o: O) => assert.equal(isRouterMcpToolOffer(o), false, o.title);
  for (const base of "router-session router-coordination router-workspace".split(" ")) {
    for (const s of [base, `${base}_14574590`]) {
      const offer = mk(ok(s, { Arguments: { body: "m1" } }));
      assert.equal(isRouterMcpToolOffer(offer), true, s);
      assert.equal(matchesScopedRouterToolOffer(offer, { marks: ["m1"] }, "other"), true, s);
      assert.equal(isRouterMcpToolOffer(mk(ok(s), { kind: "other" })), true, s);
      assert.equal(isRouterMcpToolOffer(d(`mcp_${s}_message_send`)), true, s);
    }
  }
  for (const s of "third-party router-session_1457459 router-session_1457459A".split(" "))
    no(mk(ok(s)));
  for (const p of ["{", "[]", { ServerName: rs }, { ServerName: rs, ToolName: "a b" }]) no(mk(p));
  for (const e of [{ Command: "x" }, { Arguments: [] }, { Arguments: null }]) no(mk(ok(rs, e)));
  const b1: Partial<O>[] = [{ title: "MCP Tool other" }, { input: { kind: "notReported" } }];
  for (const x of [...b1, { kind: "read" }, { locations: [{ path: "/x" }] }]) no(mk(ok(rs), x));
  for (const t of "mcp_github_x mcp_router-session_1457459_x mcp_router-session_x;rm".split(" "))
    no(d(t));
  no(d("run_command", "Run command", "execute"));
  no({ title: "Run router-coordination/message_send", kind: "execute", options });
  no(d("mcp_router-session_x", "Run mcp_router-session_x", "execute"));
  no(d("mcp_router-session_x", "Run mcp_router-session_y"));
});
