import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import {
  openReviewRequests,
  selectAgentIfAvailable,
  selectHaiku,
  selectMode,
  selectModelIfAvailable,
  sendApprovalDecision,
  switchChat,
  type Screen,
} from "./preview-tui-driver.ts";
import { fillQuestions, providerChat, startSession } from "./preview-tui-steps.ts";

beforeEach((context) => {
  if (!("mock" in context)) assert.fail("Expected a test context");
  let now = 0;
  context.mock.method(runtimeClock, "monotonicNow", () => now);
  context.mock.method(runtimeClock, "delay", async (ms: number) => {
    now += ms;
  });
});

function scriptedScreen(...frames: string[]): Screen & { actions: string[] } {
  const actions: string[] = [];
  return {
    actions,
    raw: () => frames[actions.length] ?? "Ask anything",
    flat() {
      return this.raw().replace(/\s+/gu, " ");
    },
    send(...keys) {
      actions.push(...keys);
    },
    async command(name) {
      actions.push(name);
    },
    async type(text) {
      actions.push(text);
    },
    paste() {
      assert.fail("Unexpected paste");
    },
    async stop() {
      assert.fail("Unexpected stop");
    },
  };
}

test("a draft hides the placeholder but its footer cannot supply a picker row", async () => {
  for (const border of ["╹▀▀▀", "shift+tab agents"]) {
    const modal = "Search agents\nClaude · Auto\n\ndraft\n┃ Codex · Auto\n\n\n" + border;
    const screen = scriptedScreen("", modal, modal);
    assert.equal(await selectAgentIfAvailable(screen, "Codex"), false);
    assert.deepEqual(screen.actions, ["Switch agent", "Codex", "Escape"]);
  }
});

test("new session clears a draft before checking the folder", async () => {
  const screen = scriptedScreen("", "draft", "draft", "Ask anything /work");
  await startSession(screen, "/work");
  assert.deepEqual(screen.actions, ["New session", "C-e", "C-u"]);
});

test("search selects Claude Auto directly and refuses bypass or an echoed query", async () => {
  for (const result of [
    "Claude · Auto\nBypass Permissions",
    "No results found",
    "Antigravity · Auto",
  ]) {
    const screen = scriptedScreen("", "Search agents", "Search agents Claude · Auto\n" + result);
    await assert.rejects(selectMode(screen, "Auto"), /did not highlight Claude · Auto/u);
    assert.deepEqual(screen.actions, ["Switch agent", "Claude · Auto", "Escape"]);
  }
  const screen = scriptedScreen("", "Search agents", "Search agents\nClaude · Auto");
  await selectMode(screen, "Auto");
  assert.deepEqual(screen.actions, ["Switch agent", "Claude · Auto", "Enter"]);
});

test("a result below the typed query confirms and waits for the esc bar to disappear", async () => {
  for (const query of ["Claude · Auto", "Antigravity"]) {
    const row = query === "Antigravity" ? "Antigravity · Auto" : query;
    const results = query + "     esc\n" + row;
    const screen = scriptedScreen("", "Search agents", results);
    const raw = screen.raw;
    let closePolls = 0;
    screen.raw = () => (screen.actions.at(-1) === "Enter" && closePolls < 2 ? results : raw());
    screen.flat = () => {
      if (screen.actions.at(-1) === "Enter") closePolls++;
      return screen.raw().replace(/\s+/gu, " ");
    };
    if (query === "Claude · Auto") await selectMode(screen, "Auto");
    else assert.equal(await selectAgentIfAvailable(screen, query), true);
    assert.deepEqual(screen.actions, ["Switch agent", query, "Enter"]);
    assert.equal(closePolls, 2);
  }
});

test("a query on the esc bar without a matching result dismisses the picker", async () => {
  const mode = scriptedScreen("", "Search agents", "Claude · Auto     esc\nAntigravity · Auto");
  await assert.rejects(selectMode(mode, "Auto"), /did not highlight Claude · Auto/u);
  assert.deepEqual(mode.actions, ["Switch agent", "Claude · Auto", "Escape"]);
  const agent = scriptedScreen("", "Search agents", "Antigravity     esc\nClaude · Auto");
  assert.equal(await selectAgentIfAvailable(agent, "Antigravity"), false);
  assert.deepEqual(agent.actions, ["Switch agent", "Antigravity", "Escape"]);
});

test("Codex deferral and empty results close without confirming", async () => {
  for (const result of ["Codex: start it in Codex for now", "No results found"]) {
    const screen = scriptedScreen("", "Search agents", "Search agents Codex\n" + result);
    assert.equal(await selectAgentIfAvailable(screen, "Codex"), false);
    assert.deepEqual(screen.actions, ["Switch agent", "Codex", "Escape"]);
  }
});

test("color-only agent and model matches can be confirmed", async () => {
  for (const provider of ["Codex", "Antigravity"]) {
    const screen = scriptedScreen("", "Search agents", "Search agents\n" + provider + " · Auto");
    assert.equal(await selectAgentIfAvailable(screen, provider), true);
    assert.deepEqual(screen.actions, ["Switch agent", provider, "Enter"]);
  }
  const model = scriptedScreen("", "Search models", "Search models\nGPT Luna");
  assert.equal(await selectModelIfAvailable(model, "Luna"), true);
  assert.deepEqual(model.actions, ["Switch model", "Luna", "Enter"]);
});

test("an immediate variant picker gets one Enter and must lose its esc bar", async () => {
  const screen = scriptedScreen(
    "",
    "Search models",
    "Search models\nHydrogen",
    "Select variant                                   esc",
  );
  const raw = screen.raw;
  let closePolls = 0;
  screen.raw = () => (screen.actions.length === 4 && closePolls < 2 ? "    esc" : raw());
  screen.flat = () => {
    if (screen.actions.length === 4) closePolls++;
    return screen.raw().replace(/\s+/gu, " ");
  };
  assert.equal(await selectModelIfAvailable(screen, "Hydrogen"), true);
  assert.deepEqual(screen.actions, ["Switch model", "Hydrogen", "Enter", "Enter"]);
  assert.equal(closePolls, 2);
});

test("Haiku search confirms a variant or dismisses empty results", async () => {
  const variant = scriptedScreen(
    "",
    "Search models",
    "Search models\nHaiku",
    "Select variant   esc",
  );
  await selectHaiku(variant);
  assert.deepEqual(variant.actions, ["Switch model", "Haiku", "Enter", "Enter"]);
  const empty = scriptedScreen("", "Search models", "Search models\nNo results found");
  await selectHaiku(empty);
  assert.deepEqual(empty.actions, ["Switch model", "Haiku", "Escape"]);
});

test("review uses the current command and dismisses an unavailable command before fallback", async () => {
  const current = "Review approvals and questions";
  const shown = (text: string) => text.includes("Question");
  const screen = scriptedScreen("", "Question");
  await openReviewRequests(screen, shown);
  assert.deepEqual(screen.actions, [current]);
  const legacy = scriptedScreen("", "Unknown command", "", "Question");
  await openReviewRequests(legacy, shown);
  assert.deepEqual(legacy.actions, [current, "Escape", "Review requests"]);
});

test("Other… on each page opens text input and clipped review still sends both answers", async () => {
  for (const tab of [true, false]) {
    const screen = scriptedScreen(
      "Question 1/2 Enter confirm\n> [ ] │ Default\n  [ ] │ Other…",
      "Question 1/2 Enter confirm\n> [ ] │ Other…",
      "Question 1/2 Type your answer",
      "Question 1/2 v2.4-alpha" + (tab ? " Tab next" : ""),
      ...(tab ? ["Question 1/2 v2.4-alpha"] : []),
      "Question 2/2 Enter confirm\n> Default\n  Other…",
      "Question 2/2 Enter confirm\n> Other…",
      "Question 2/2 Type your answer",
      "Question 2/2 two-fields-ok",
      "Review answers v2.4-alpha two-fields-ok Enter send",
    );
    await fillQuestions(screen);
    assert.deepEqual(screen.actions, [
      "Down",
      "Enter",
      "v2.4-alpha",
      ...(tab ? ["Tab"] : []),
      "Enter",
      "Down",
      "Enter",
      "two-fields-ok",
      "Enter",
      "Enter",
    ]);
  }
});

test("the Home Codex toast neither hides Antigravity nor supplies a Codex row", async () => {
  for (const header of ["Search agents", "Select agent"]) {
    const modal = header + "\n> Codex: start it in Codex for now\n> Antigravity · Auto";
    const agent = scriptedScreen("", header, modal);
    assert.equal(await selectAgentIfAvailable(agent, "Antigravity"), true);
    assert.deepEqual(agent.actions, ["Switch agent", "Antigravity", "Enter"]);
    const codex = scriptedScreen("", header, modal);
    assert.equal(await selectAgentIfAvailable(codex, "Codex"), false);
    assert.deepEqual(codex.actions, ["Switch agent", "Codex", "Escape"]);
  }
});

test("an unavailable Codex chat stays untested without creating an external session", async () => {
  const screen = scriptedScreen(
    "",
    "Ask anything /work",
    "Search agents",
    "Codex: start it in Codex for now",
  );
  const result = await providerChat(
    {
      screen,
      async capture() {
        assert.fail();
      },
    },
    "/work",
    "Codex",
  );
  assert.deepEqual(result, {
    status: "notRun",
    observed: "the app cannot do this yet (Codex: start it in Codex for now)",
  });
  assert.deepEqual(screen.actions, ["New session", "Switch agent", "Codex", "Escape"]);
});

test("approval waits the remainder of 800 ms before Enter", async () => {
  for (const moves of [[], ["Allow once > Allow always Decline"]]) {
    const screen = scriptedScreen("F7 Review requests", ...moves, "> Allow once Decline");
    const send = screen.send;
    const start = runtimeClock.monotonicNow();
    screen.send = (...keys) => {
      if (keys[0] === "Enter") assert.equal(runtimeClock.monotonicNow() - start, 800);
      send(...keys);
    };
    await sendApprovalDecision(screen, true);
    assert.deepEqual(screen.actions, ["F7", ...moves.map(() => "Left"), "Enter"]);
  }
});

test("Chats opens the session picker directly without waiting on a missing command", async () => {
  const screen = scriptedScreen(
    "Ask anything",
    "Sessions\n> nonce\nEnter switch",
    "prompt nonce reply nonce",
  );
  await switchChat(screen, "nonce");
  assert.deepEqual(screen.actions, ["Chats", "Enter"]);
});

test("an unavailable palette screen with an esc bar dismisses with Escape before F6", async () => {
  const screen = scriptedScreen(
    "Ask anything",
    "Chats   esc\n┃ Rename Switchboard session   Session\n  Search sessions",
    "Ask anything",
    "Sessions\n> nonce\nEnter switch",
    "prompt nonce reply nonce",
  );
  screen.command = async (name) => {
    screen.actions.push(name);
    throw new Error("timed out waiting for palette");
  };
  await switchChat(screen, "nonce");
  assert.deepEqual(screen.actions, ["Chats", "Escape", "F6", "Enter"]);
});

test("Chats dismisses a rename dialog before F6 and retries with /sessions on timeout", async () => {
  for (const retry of [false, true]) {
    const screen = scriptedScreen(
      "",
      "New session title",
      "Ask anything",
      ...(retry ? ["Ask anything", "/sessions"] : []),
      "Sessions\n> nonce\nEnter switch",
      "prompt nonce reply nonce",
    );
    await switchChat(screen, "nonce");
    assert.deepEqual(screen.actions, [
      "Chats",
      "Escape",
      "F6",
      ...(retry ? ["/sessions", "Enter"] : []),
      "Enter",
    ]);
  }
});

test("questions scroll past two visible choices to highlight Other…", async () => {
  const screen = scriptedScreen(
    "Question 1/2 ↑ ↓ choose Enter confirm\n> A\n  B",
    "Question 1/2 ↑ ↓ choose Enter confirm\n  A\n> B",
    "Question 1/2 ↑ ↓ choose Enter confirm\n  B\n> [ ] │ Other…",
    "Question 1/2 Type your answer",
    "Question 1/2 v2.4-alpha",
    "Question 2/2 Type your answer",
    "Question 2/2 two-fields-ok",
  );
  await fillQuestions(screen);
  assert.deepEqual(screen.actions, [
    "Down",
    "Down",
    "Enter",
    "v2.4-alpha",
    "Enter",
    "two-fields-ok",
    "Enter",
  ]);
});

test("Type my answer without Other… requires an editable answer field", async () => {
  const choices = "↑ ↓ choose Enter confirm\n";
  for (const editable of [true, false]) {
    const screen = scriptedScreen(
      ...Array<string>(9).fill(choices + "  Type my answer\n> A"),
      choices + "> Type my answer\n  A",
      editable ? "Question 1/2 Type your answer" : "Question 1/2",
      "Question 1/2 v2.4-alpha",
      "Question 2/2 Type your answer",
      "Question 2/2 two-fields-ok",
    );
    const selection = [...Array<string>(8).fill("Down"), "Up", "Enter"];
    if (editable) {
      await fillQuestions(screen);
      assert.deepEqual(screen.actions, [
        ...selection,
        "v2.4-alpha",
        "Enter",
        "two-fields-ok",
        "Enter",
      ]);
    } else {
      await assert.rejects(
        fillQuestions(screen),
        /timed out waiting for free text following choices/u,
      );
      assert.deepEqual(screen.actions, selection);
    }
  }
});

test("a choice list without a text option never confirms an unrelated answer", async () => {
  const screen = scriptedScreen(...Array<string>(17).fill("↑ ↓ choose Enter confirm\n> A"));
  await assert.rejects(
    fillQuestions(screen),
    /Question did not offer Other… or a free-text choice/u,
  );
  assert.deepEqual(screen.actions, [
    ...Array<string>(8).fill("Down"),
    ...Array<string>(8).fill("Up"),
  ]);
});
