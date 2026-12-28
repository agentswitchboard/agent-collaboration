import assert from "node:assert/strict";
import { once } from "node:events";
import fs, { mkdirSync, mkdtempSync, renameSync, rmSync, symlinkSync } from "node:fs";
import { createServer } from "node:net";
import { join, relative, resolve } from "node:path";
import { test } from "node:test";
import { z } from "zod";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { replenishBearer } from "./preview-tui.ts";
import {
  BlankPicture,
  newChat,
  validatePreviewPaths,
  transcriptShown,
  switchChat,
  setFolder,
  selectHaiku,
  selectMode,
  sendApprovalDecision,
  sendPrompt,
  type Screen,
} from "./preview-tui-driver.ts";
import { walkRows } from "./preview-tui-walk.ts";

test("each spent bridge bearer is replaced by a fresh private file", (context) => {
  const root = mkdtempSync(join(import.meta.dirname, "bearers-"));
  context.after(() => rmSync(root, { recursive: true, force: true }));
  const ids = new Set<string>();
  for (const name of ["daemon", "gateway"] as const) {
    const file = join(root, `${name}.bearer`);
    for (let dial = 0; dial < 2; dial++) {
      fs.writeFileSync(file, "");
      const spent = fs.statSync(file);
      replenishBearer(file, name);
      const fresh = fs.statSync(file);
      assert.notEqual(fresh.ino, spent.ino);
      assert.equal(fresh.mode & 0o777, 0o600);
      assert.equal(fresh.nlink, 1);
      const value = fs.readFileSync(file, "utf8");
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

test("new chat waits before F5 and picks Claude Auto before Haiku", async (context) => {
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
    await newChat(screen, "/work", "nonce", first);
    assert.deepEqual(screen.actions[0], first ? ["Escape"] : ["command", "New session"]);
    assert.deepEqual(screen.actions[1], ["F5"]);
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
    if (step === 7) throw new Error("no approval");
    return { observed: "visible", seconds: step / 2 };
  });
  assert.deepEqual(seen, [1, 2, 5, 7, 9]);
  assert.equal(report.startToChatListSeconds, 0.5);
  assert.equal(report.chatSwitchRoundtripSeconds, 2.5);
  assert.deepEqual(
    report.rows.map((row) => row.status),
    ["passed", "failed", "notRun", "notRun", "passed", "notRun", "failed", "notRun", "passed"],
  );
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
  assert.equal(report.rows.filter((row) => row.status === "failed").length, 5);
});
test("F6 switches by arrow and checks the transcript after closing the picker", async (context) => {
  const keys: string[] = [];
  context.mock.method(runtimeClock, "delay", async (ms: number) => {
    keys.push(`wait ${ms}`);
  });
  let reads = 0;
  const screen: Screen = {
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
    send(...keys) {
      actions.push(keys);
    },
    async command(name) {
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

test("sendPrompt waits 150 ms after typing before pressing Enter", async (context) => {
  const screen = pickerScreen(() => "");
  context.mock.method(runtimeClock, "delay", async (ms: number) => {
    await Promise.resolve();
    screen.actions.push(["wait", String(ms)]);
  });
  await sendPrompt(screen, "second");
  assert.deepEqual(screen.actions, [["type", "second"], ["wait", "150"], ["Enter"]]);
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
  const agent = pickerScreen(() =>
    agent.actions.at(-1)?.[1] === "Claude · Accept edits"
      ? "┃ Claude · Accept edits"
      : "┃ Claude · Manual",
  );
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
  const screen = pickerScreen(() => "Select agent\n┃ Antigravity · Auto\n  Claude · Auto");
  await assert.rejects(selectMode(screen, "Auto"), /Claude · Auto/u);
  assert.deepEqual(screen.actions.at(-1), ["type", "Claude · Auto"]);
  assert.ok(!screen.actions.some(([key]) => key === "Enter"));
});

test("approval decisions are literal terminal input", () => {
  const screen = pickerScreen(() => "");
  sendApprovalDecision(screen, true);
  sendApprovalDecision(screen, false);
  assert.deepEqual(screen.actions, [
    ["-l", "a"],
    ["-l", "d"],
  ]);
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
