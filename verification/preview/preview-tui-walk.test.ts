import assert from "node:assert/strict";
import { once } from "node:events";
import fs, { mkdirSync, mkdtempSync, renameSync, rmSync, symlinkSync } from "node:fs";
import { createServer } from "node:net";
import { join, relative, resolve } from "node:path";
import { test } from "node:test";
import { z } from "zod";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { matchBridgeBearer, replenishBearer } from "./preview-tui.ts";
import {
  BlankPicture,
  newChat,
  validatePreviewPaths,
  transcriptShown,
  switchChat,
  setFolder,
  selectAgent,
  selectModelIfAvailable,
  selectHaiku,
  selectMode,
  sendApprovalDecision,
  sendPrompt,
  type Screen,
} from "./preview-tui-driver.ts";
import { fillQuestions } from "./preview-tui-steps.ts";
import { approvalTurnSettled, walkRows } from "./preview-tui-walk.ts";

test("bridge upgrades require an exact active bearer protocol", () => {
  const expected = { daemon: "preview-daemon-right", gateway: "preview-gateway-right" };
  for (const role of ["daemon", "gateway"] as const)
    assert.equal(
      matchBridgeBearer("switchboard.v1, bearer." + expected[role] + " ", expected),
      role,
    );
  for (const header of [
    "bearer.anything",
    "bearer.preview-daemon-wrong",
    "switchboard.v1",
    "notbearer.preview-daemon-right",
    "bearer.",
    "bearer.preview-daemon-📚",
  ])
    assert.equal(matchBridgeBearer(header, expected), undefined);
});

test("each spent bridge bearer is replaced by a fresh private file", (context) => {
  const root = mkdtempSync(join(import.meta.dirname, "bearers-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  const ids = new Set<string>();
  for (const name of ["daemon", "gateway"] as const) {
    const file = join(root, `${name}.bearer`);
    for (let dial = 0; dial < 2; dial++) {
      fs.writeFileSync(file, "");
      const spent = fs.statSync(file);
      const token = replenishBearer(file, name);
      const expected = { daemon: "", gateway: "", [name]: token };
      assert.equal(matchBridgeBearer("bearer." + token, expected), name);
      for (const old of ids)
        assert.equal(matchBridgeBearer("bearer.preview-" + name + "-" + old, expected), undefined);
      const fresh = fs.statSync(file);
      assert.notEqual(fresh.ino, spent.ino);
      assert.equal(fresh.mode & 0o777, 0o600);
      assert.equal(fresh.nlink, 1);
      const value = fs.readFileSync(file, "utf8");
      assert.equal(token, value.trim());
      const id = z.uuidv7().parse(value.trim().slice(-36));
      assert.equal(value, `preview-${name}-${id}\n`);
      assert.ok(!ids.has(id));
      ids.add(id);
    }
  }
});

test("F6 returns from row one to the target on row zero before scanning down", async (context) => {
  const waits: number[] = [];
  context.mock.method(runtimeClock, "delay", async (ms: number) => {
    waits.push(ms);
  });
  const screen = pickerScreen(() => {
    const key = screen.actions.at(-1)?.[0];
    if (key === "Enter") return "prompt second reply second";
    return key === "Up" ? "Sessions F6\n> second\n  first" : "Sessions F6\n  second\n> first";
  });
  await switchChat(screen, "second");
  assert.deepEqual(screen.actions, [["F6"], ["Up"], ["Enter"]]);
  assert.deepEqual(waits, [150, 40]);
});

test("preview accepts only its own socket without resolving it", async (context) => {
  const root = mkdtempSync(join(relative(process.cwd(), import.meta.dirname), "socket-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  const state = fs.realpathSync(root);
  const socket = join(state, "tui", "gateway.sock");
  const uiHome = join(state, "tui", "ui-home");
  mkdirSync(uiHome, { recursive: true });
  const server = createServer();
  // Bind by relative path to fit the Unix socket name limit in deep worktrees.
  server.listen(relative(process.cwd(), socket));
  await once(server, "listening");
  try {
    const paths = context.mock.method(fs, "realpathSync");
    validatePreviewPaths(state, socket, uiHome);
    assert.ok(paths.mock.calls.every(({ arguments: [path] }) => path !== socket));
    symlinkSync(state, join(root, "alias"));
    validatePreviewPaths(resolve(root, "alias"), socket, uiHome);
    const wrongName = join(state, "tui", "other.sock");
    renameSync(socket, wrongName);
    symlinkSync(wrongName, socket);
    const rejected = /expected this preview's app socket and UI home/u;
    assert.throws(() => validatePreviewPaths(state, socket, uiHome), rejected);
    assert.throws(() => validatePreviewPaths(state, wrongName, uiHome), rejected);
    const wrongParent = join(state, "gateway.sock");
    renameSync(wrongName, wrongParent);
    assert.throws(() => validatePreviewPaths(state, wrongParent, uiHome), rejected);
  } finally {
    server.close();
    await once(server, "close");
  }
});

test("new chat waits before Choose folder and picks Claude Auto before Haiku", async (context) => {
  const delays: number[] = [];
  context.mock.method(runtimeClock, "delay", async (ms: number) => {
    delays.push(ms);
  });
  for (const first of [true, false]) {
    delays.length = 0;
    let listReads = 0;
    const screen = pickerScreen((count) => {
      if (count === 1 && first && listReads++ === 0) return "Sessions F6";
      if (count === 2) {
        if (first) assert.ok(listReads >= 2);
        assert.equal(delays.at(-1), first ? 200 : 250);
        return "Folder\n┃ Type a folder";
      }
      const last = screen.actions.at(-1);
      if (last?.[1] === "Switch model") return "Select model\n┃ Haiku";
      if (last?.[1] === "Switch agent" || last?.[0] === "Up")
        return "Select agent\n┃ Claude · Manual";
      if (last?.[0] === "Down") return "┃ Claude · Auto";
      return "prompt nonce reply nonce";
    });
    screen.command = async (name) => {
      screen.actions.push(["command", name]);
    };
    await newChat(screen, "/work", "nonce", first);
    assert.deepEqual(screen.actions[0], first ? ["Escape"] : ["command", "New session"]);
    assert.deepEqual(screen.actions[1], ["command", "Choose folder"]);
    assert.deepEqual(screen.actions.slice(5, -2), [
      ["command", "Switch agent"],
      ...Array(12).fill(["Up"]),
      ["Down"],
      ["Enter"],
      ["command", "Switch model"],
      ["Enter"],
    ]);
  }
});

test("a blank picture and an ordinary failure leave every later step visible", async () => {
  const seen: number[] = [];
  const report = await walkRows(async (step) => {
    seen.push(step);
    if (step === 2) throw new BlankPicture("empty capture");
    if (step === 4) return { status: "notRun", observed: "Codex debug proxy not configured" };
    if (step === 7) throw new Error("no approval");
    return { observed: "visible", seconds: step / 2 };
  });
  assert.deepEqual(seen, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
  assert.equal(report.startToChatListSeconds, 0.5);
  assert.equal(report.chatSwitchRoundtripSeconds, 2.5);
  assert.deepEqual(
    report.rows.map((row) => row.status),
    ["passed", "failed", "passed", "notRun", "passed", "passed", "failed", "passed", "passed"],
  );
  assert.equal(report.rows[3]?.picture, undefined);
  assert.equal(report.rows[3]?.observed, "Codex debug proxy not configured");
  assert.equal(report.rows[1]?.picture, "blank");
  assert.equal(report.rows[6]?.observed, "no approval");
});
test("a failed launch yields nine rows and no invented timings", async () => {
  const report = await walkRows(async () => {
    throw new Error("no screen");
  });
  assert.equal(report.rows.length, 9);
  assert.equal(report.startToChatListSeconds, null);
  assert.equal(report.chatSwitchRoundtripSeconds, null);
  assert.equal(report.rows.filter((row) => row.status === "failed").length, 9);
});
test("F6 switches by arrow and checks the transcript after closing the picker", async (context) => {
  const keys: string[] = [];
  context.mock.method(runtimeClock, "delay", async (ms: number) => {
    keys.push(`wait ${ms}`);
  });
  let reads = 0;
  const screen: Screen = {
    paste() {
      assert.fail();
    },
    send(...input) {
      keys.push(...input);
    },
    raw() {
      if (keys.at(-1) === "Enter") return "prompt nonce reply nonce";
      return keys.includes("Down") ? "Sessions F6\n> nonce nonce" : "Sessions F6\n> other";
    },
    flat() {
      reads += 1;
      return this.raw();
    },
    async type() {
      assert.fail("picker cannot filter");
    },
    async command() {
      assert.fail();
    },
    async stop() {
      assert.fail();
    },
  };
  await switchChat(screen, "nonce");
  assert.deepEqual(keys, ["F6", "wait 150", "Down", "wait 80", "Enter"]);
  assert.equal(reads, 2);
});

function pickerScreen(frame: (actions: number) => string): Screen & { actions: string[][] } {
  const actions: string[][] = [];
  return {
    actions,
    paste(text) {
      actions.push(["paste", text]);
    },
    send(...keys) {
      actions.push(keys);
    },
    async command(name) {
      if (name === "Chats" || name === "Choose folder") throw new Error("legacy");
      actions.push(["command", name]);
    },
    async type(text) {
      actions.push(["type", text]);
    },
    raw() {
      return frame(actions.length);
    },
    flat() {
      return this.raw().replace(/\s+/gu, " ");
    },
    async stop() {
      assert.fail("unexpected teardown");
    },
  };
}

test("sendPrompt presses Enter immediately after typing", async (context) => {
  const screen = pickerScreen(() => "");
  context.mock.method(runtimeClock, "delay", async (ms: number) => {
    await Promise.resolve();
    screen.actions.push(["wait", String(ms)]);
  });
  await sendPrompt(screen, "second");
  assert.deepEqual(screen.actions, [["type", "second"], ["Enter"]]);
});

test("F6 ignores prompt bars and arrows above the selected session", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen(() => {
    if (screen.actions.at(-1)?.[0] === "Enter") return "firstbb54587ef94b firstbb54587ef94b";
    return "┃ prompt\n> other\nSessions F6\n  > Firstbb54587ef94b\nEnter switch";
  });
  await switchChat(screen, "firstbb54587ef94b");
  assert.deepEqual(screen.actions, [["F6"], ["Enter"]]);
});

test("F6 skips current and synthetic rows and verifies the auto-titled chat", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const nonce = "first21d529f4be15";
  let transcriptReads = 0;
  const screen = pickerScreen((count) => {
    if (screen.actions.at(-1)?.[0] === "Enter") {
      transcriptReads++;
      if (transcriptReads === 1) return `Sessions F6 ${nonce} ${nonce}`;
      if (transcriptReads === 2) return `title ${nonce}`;
      return `prompt ${nonce} reply ${nonce}`;
    }
    const rows = ["Current chat", "9b92e59d  [claude]", "Literal string echo request"];
    const lines = rows.map((row, i) => `  ${i === count - 1 ? ">" : " "} ${row}`);
    return "Sessions F6\n" + lines.join("\n");
  });
  await switchChat(screen, nonce);
  assert.deepEqual(screen.actions, [["F6"], ["Down"], ["Down"], ["Enter"]]);
  assert.equal(transcriptReads, 3);
});

test("F6 skips the admitted session and matches capitalized or truncated titles", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  for (const [nonce, title] of [
    ["first21d529f4be15", "First21d529f4be15"],
    ["secondeea5b3123456", "Reply with ONLY: secondeea5b…"],
  ] as const) {
    const screen = pickerScreen((count) => {
      if (screen.actions.at(-1)?.[0] === "Enter") return `prompt ${nonce} reply ${nonce}`;
      const rows = ["current", "c40dfd27", title];
      const lines = rows.map((row, i) => `  ${i === count - 1 ? ">" : " "} ${row}`);
      return "Sessions F6\n" + lines.join("\n");
    });
    await switchChat(screen, nonce);
    assert.deepEqual(screen.actions, [["F6"], ["Down"], ["Down"], ["Enter"]]);
  }
});

test("F6 closes without selecting an unrelated session after ten moves", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen(() => {
    assert.notEqual(screen.actions.at(-1)?.[0], "Enter");
    return "Sessions F6\n  > c40dfd27\n    first21d529f4be15";
  });
  await assert.rejects(
    switchChat(screen, "first21d529f4be15"),
    /chat picker did not highlight first21d529f4be15/u,
  );
  assert.deepEqual(screen.actions, [["F6"], ...Array(10).fill(["Down"]), ["Escape"]]);
});

test("F5 moves to the folder entry before typing the path", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen((count) => {
    if (count === 1) return "Folder\n> Recent\n  Type a folder";
    if (count === 2) return "Folder\n  Recent\n┃ Type a folder";
    return "Chat";
  });
  await setFolder(screen, "/work");
  assert.deepEqual(screen.actions, [["F5"], ["Down"], ["Enter"], ["type", "/work"], ["Enter"]]);
});

test("model selection follows the highlighted row and confirms the variant", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen((count) => {
    if (count === 1) return "favorite ctrl+f\n┃ Sonnet\n  Haiku";
    if (count === 2) return "favorite ctrl+f\n  Sonnet\n┃ Haiku";
    return count === 3 ? "Select variant" : "Chat";
  });
  await selectHaiku(screen);
  assert.deepEqual(screen.actions, [["command", "Switch model"], ["Down"], ["Enter"], ["Enter"]]);
});

test("agent selection resets to the top and follows the highlighted Claude mode", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen((count) =>
    count < 14 ? "Select agent\n┃ Claude · Auto\n  Claude · Manual" : "┃ ▪ Claude · Manual",
  );
  await selectMode(screen, "Manual");
  assert.deepEqual(screen.actions, [
    ["command", "Switch agent"],
    ...Array(12).fill(["Up"]),
    ["Down"],
    ["Enter"],
  ]);
});

test("Auto waits until the first marked Claude row changes from Plan to Auto", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen((count) => {
    if (count < 14) return "Select agent\n┃ ▪ Claude · Plan\n┃ Claude · Auto";
    return "┃ ▪ Claude · Auto";
  });
  await selectMode(screen, "Auto");
  assert.deepEqual(screen.actions.slice(13), [["Down"], ["Enter"]]);
});

test("model and agent pickers type the target only after bounded navigation", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const model = pickerScreen(() => "Select model\n┃ Sonnet");
  const agent = pickerScreen(() => {
    const last = agent.actions.at(-1);
    if (last?.[0] === "Enter") return "Ask anything";
    return last?.[1] === "Claude · Accept edits"
      ? "Select agent\n┃ Claude · Accept edits"
      : "Select agent\n┃ Claude · Manual";
  });
  await selectHaiku(model);
  await selectMode(agent, "Accept edits");
  assert.deepEqual(model.actions, [
    ["command", "Switch model"],
    ...Array(16).fill(["Down"]),
    ["type", "Haiku"],
    ["Enter"],
  ]);
  assert.deepEqual(agent.actions, [
    ["command", "Switch agent"],
    ...Array(12).fill(["Up"]),
    ...Array(24).fill(["Down"]),
    ["type", "Claude · Accept edits"],
    ["Enter"],
  ]);
});

test("Auto filters by Claude when navigation only highlights Antigravity", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen(() => {
    const last = screen.actions.at(-1);
    if (last?.[0] === "Enter") return "Chat";
    if (last?.[1] === "Claude · Auto") return "Select agent\n┃ ▪ Claude · Auto";
    return "Select agent\n┃ Antigravity · Auto\n  Claude · Auto";
  });
  await selectMode(screen, "Auto");
  assert.deepEqual(screen.actions, [
    ["command", "Switch agent"],
    ...Array(12).fill(["Up"]),
    ...Array(24).fill(["Down"]),
    ["type", "Claude · Auto"],
    ["Enter"],
  ]);
});

test("Auto refuses Enter if filtering still highlights Antigravity", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen(() =>
    screen.actions.at(-1)?.[0] === "Escape"
      ? "Ask anything"
      : "Select agent\n┃ Antigravity · Auto\n  Claude · Auto",
  );
  await assert.rejects(selectMode(screen, "Auto"), /Claude · Auto/u);
  assert.deepEqual(screen.actions.slice(-2), [["type", "Claude · Auto"], ["Escape"]]);
  assert.ok(!screen.actions.some(([key]) => key === "Enter"));
});

test("approval settlement distinguishes Declined from an active Decline action", (): void => {
  assert.equal(approvalTurnSettled("Declined; no reason reported\nReady"), true);
  assert.equal(approvalTurnSettled("Ready\n[a] Allow once [d] Decline"), false);
  assert.equal(approvalTurnSettled("Ready\nDecline"), false);
  assert.equal(approvalTurnSettled("Ready\nReview requests"), false);
  assert.equal(approvalTurnSettled("Ready\nAllow once"), false);
  assert.equal(approvalTurnSettled("Declined; no reason reported\nRunning"), false);
});

test("approval decisions use literal keys on the legacy card", async () => {
  for (const allow of [true, false]) {
    const screen = pickerScreen((count) =>
      count ? "[a] Allow once [d] Decline" : "F7 Review requests",
    );
    await sendApprovalDecision(screen, allow);
    assert.deepEqual(screen.actions, [["F7"], ["-l", allow ? "a" : "d"]]);
  }
});

test("Review requests never confirms Allow always while navigating", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  for (const allow of [true, false]) {
    const screen = pickerScreen((count) => {
      if (!count) return "Review requests";
      if (count === 1) return "Allow once > Allow always Decline";
      return allow ? "> Allow once Allow always Decline" : "Allow once Allow always > Decline";
    });
    await sendApprovalDecision(screen, allow);
    assert.deepEqual(screen.actions, [
      ["command", "Review approvals and questions"],
      [allow ? "Left" : "Right"],
      ["Enter"],
    ]);
  }
  const stuck = pickerScreen(() => "Allow once > Allow always Decline");
  await assert.rejects(sendApprovalDecision(stuck, true), /did not highlight/u);
  assert.ok(!stuck.actions.some(([key]) => key === "Enter"));
});

test("remembered folder and Chats use the current app", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen((count) => {
    if (!count) return "/work";
    if (count === 1) return "> unrelated\nSessions\n> nonce\nEnter switch";
    return "prompt nonce reply nonce";
  });
  screen.command = async (name) => {
    screen.actions.push(["command", name]);
  };
  await setFolder(screen, "/work");
  await switchChat(screen, "nonce");
  assert.deepEqual(screen.actions, [["command", "Chats"], ["Enter"]]);
  assert.equal(transcriptShown("Sessions nonce nonce Enter switch", "nonce"), false);
});

test("a composer mode below Ask anything cannot confirm a modal selection", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen(() =>
    screen.actions.at(-1)?.[0] === "Escape"
      ? "Ask anything\n┃ Claude · Auto"
      : "Search agents\n┃ Antigravity · Auto\nAsk anything\n┃ Claude · Auto",
  );
  await assert.rejects(selectMode(screen, "Auto"), /did not highlight/u);
  assert.deepEqual(screen.actions.slice(-2), [["type", "Claude · Auto"], ["Escape"]]);
});

test("the first chat can use the agent default when Haiku is unavailable", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen(() => {
    const key = screen.actions.at(-1)?.[0];
    if (key === "Escape") return "Ask anything";
    return key === "type" ? "Select model\nNo results found" : "Select model";
  });
  await selectHaiku(screen);
  assert.deepEqual(screen.actions.slice(-2), [["type", "Haiku"], ["Escape"]]);
});

test("a picker match or lone title cannot prove the chat transcript", () => {
  assert.equal(transcriptShown("Sessions F6 nonce nonce", "nonce"), false);
  assert.equal(transcriptShown("title nonce", "nonce"), false);
  assert.equal(transcriptShown("prompt nonce reply nonce", "nonce"), true);
});
test("failure capture preserves the original failure and records a blank screen", async () => {
  const report = await walkRows(
    async (step) => {
      if (step === 1) throw new Error("chat list timed out");
      if (step === 5) throw new Error("switch failed");
      return { observed: "visible" };
    },
    async (step) => {
      if (step === 5) return "Sessions F6\n  > First";
      throw new BlankPicture("blank");
    },
  );
  assert.equal(report.rows[0]?.picture, "blank");
  assert.equal(report.rows[0]?.lastScreen, "");
  assert.equal(report.rows[4]?.lastScreen, "Sessions F6\n  > First");
  assert.equal(report.rows[0]?.observed, "chat list timed out");
  assert.equal(report.rows[1]?.status, "passed");
});

test("agent and model filters only confirm rows above the composer", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const wrong = pickerScreen(() =>
    wrong.actions.at(-1)?.[0] === "Escape"
      ? "Ask anything\n┃ Codex"
      : "Select agent\n┃ Claude · Auto\nAsk anything\n┃ Codex",
  );
  await assert.rejects(selectAgent(wrong, "Codex"), /did not highlight/u);
  assert.deepEqual(wrong.actions.slice(-2), [["type", "Codex"], ["Escape"]]);
  const agent = pickerScreen((count) =>
    count === 3 ? "Ask anything" : "Select agent\n┃ Codex · Auto",
  );
  await selectAgent(agent, "Codex");
  assert.deepEqual(agent.actions, [["command", "Switch agent"], ["type", "Codex"], ["Enter"]]);
  const missing = pickerScreen((count) =>
    count === 3 ? "Ask anything" : "Select model\nNo results found",
  );
  assert.equal(await selectModelIfAvailable(missing, "Luna"), false);
  assert.deepEqual(missing.actions.at(-1), ["Escape"]);
  const model = pickerScreen((count) =>
    count === 4 ? "Ask anything" : count === 3 ? "Select variant" : "Select model\n┃ Hydrogen",
  );
  assert.equal(await selectModelIfAvailable(model, "Hydrogen"), true);
  assert.deepEqual(model.actions.slice(-2), [["Enter"], ["Enter"]]);
});

test("two-page questions review both answers before sending", async (context) => {
  context.mock.method(runtimeClock, "delay", async () => {});
  const screen = pickerScreen((count) => {
    if (count < 2) return "Question 1 of 2 Type your answer Tab next";
    if (count < 4) return "Question 2 of 2 Type your answer Enter review";
    return "Review answers v2.4-alpha two-fields-ok Enter send";
  });
  await fillQuestions(screen);
  assert.deepEqual(screen.actions, [
    ["type", "v2.4-alpha"],
    ["Tab"],
    ["type", "two-fields-ok"],
    ["Enter"],
    ["Enter"],
  ]);
});
