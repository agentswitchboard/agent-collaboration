import { spawn } from "node:child_process";
import { lstatSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { requestIdentity } from "../clients/request-identity.ts";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { required } from "../release/release-schemas.ts";
import { loadState } from "./preview-down.ts";
import { walkNotRun } from "./preview-report.ts";
import { walkReportSchema, type ReadyState, type WalkReport } from "./preview-schemas.ts";
import {
  BlankPicture,
  echo,
  launchDriver,
  newChat,
  selectHaiku,
  selectMode,
  sendApprovalDecision,
  sendPrompt,
  switchChat,
  waitFor,
  type Driver,
} from "./preview-tui-driver.ts";

import { startSession, providerChat, readPictures, answerQuestions } from "./preview-tui-steps.ts";

interface Result {
  status?: "notRun";
  observed: string;
  seconds?: number;
}
type Step = (step: number) => Promise<Result>;
export async function walkRows(
  perform: Step,
  captureFailure?: (step: number) => Promise<string | undefined>,
): Promise<WalkReport> {
  const report = walkNotRun("walk step did not run");
  for (const row of report.rows) {
    try {
      const result = await perform(row.step);
      if (result.status === "notRun") {
        row.observed = result.observed;
        continue;
      }
      Object.assign(row, result, { status: "passed", picture: "shown" });
      if (row.step === 1) report.startToChatListSeconds = result.seconds ?? null;
      if (row.step === 5) report.chatSwitchRoundtripSeconds = result.seconds ?? null;
    } catch (error) {
      try {
        const lastScreen = await captureFailure?.(row.step);
        if (lastScreen !== undefined) row.lastScreen = lastScreen;
      } catch (captureError) {
        if (captureError instanceof BlankPicture) row.picture = "blank";
      }
      row.status = "failed";
      row.observed = (error instanceof Error ? error.message : String(error)) || "walk step failed";
      if (error instanceof BlankPicture) row.picture = "blank";
      if (row.picture === "blank") row.lastScreen = "";
    }
  }
  return walkReportSchema.parse(report);
}

export function approvalTurnSettled(text: string): boolean {
  return (
    /\bReady\b/u.test(text) &&
    !text.includes("Review requests") &&
    !text.includes("Allow once") &&
    !/\bDecline\b/u.test(text)
  );
}

async function approval(driver: Driver, folder: string, allow: boolean): Promise<void> {
  const { screen } = driver;
  const tag = (allow ? "allow" : "decline") + requestIdentity().slice(-12);
  const file = join(folder, tag);
  if (!/^[a-zA-Z0-9_./-]+$/u.test(file) || lstatSync(file, { throwIfNoEntry: false }))
    throw new Error("unsafe or existing approval file");
  await sendPrompt(
    screen,
    `Run this exact bash command using the Bash tool without modifying it: sh -c "printf '${tag}\\n' > ${file} && echo ${tag}"`,
  );
  await waitFor(
    screen,
    "approval request",
    (text) => /Review requests|Approval|needs you/iu.test(text),
    45000,
  );
  await sendApprovalDecision(screen, allow);
  await waitFor(screen, "turn settlement", approvalTurnSettled, 35000);
  await driver.capture(allow ? "app-7-allow" : "app-7-decline");
  const entry = lstatSync(file, { throwIfNoEntry: false });
  if (allow ? !entry?.isFile() || !readFileSync(file, "utf8").includes(tag) : !!entry)
    throw new Error(
      allow ? "allowed command did not write its tag" : "declined command created a file",
    );
}

async function restart(state: ReadyState): Promise<void> {
  const node = process.env["PREVIEW_NODE"] ?? "node";
  const env = { ...process.env };
  delete env["SWITCHBOARD_SESSION_ID"];
  const child = spawn(
    node,
    [
      join(import.meta.dirname, "preview.ts"),
      "restart-mac",
      "--state-dir",
      state.stateDirectory,
      "--mac",
      "mac-a",
    ],
    { env, stdio: ["ignore", 2, 2] },
  );
  await new Promise<void>((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code) => {
      if (code === 0) resolve();
      else reject(new Error("restart-mac exited " + code));
    });
  });
}

const disconnected = /Disconnected|Unavailable|Returning|Reconnecting|F8 Refresh/iu;
async function observeRestart(driver: Driver, state: ReadyState, folder: string): Promise<void> {
  const { screen } = driver;
  await startSession(screen, folder);
  await selectMode(screen, "Auto");
  await selectHaiku(screen);
  const tag = "restart" + requestIdentity().slice(-12);
  await sendPrompt(
    screen,
    `Run this exact bash command using the Bash tool without modifying it: sh -c "sleep 12 && echo ${tag}" and then reply with ONLY: ${tag}`,
  );
  await waitFor(
    screen,
    "answer in progress before restart",
    (text) =>
      /Working|Running|Thinking|Generating|Esc.*(?:stop|interrupt|cancel)|sleep 12/iu.test(text) &&
      (!/\bReady\b/u.test(text) || text.split(tag).length < 3),
    15_000,
  );
  await restart(state);
  const start = runtimeClock.monotonicNow();
  await driver.capture("app-9-0s");
  await runtimeClock.delay(Math.max(0, start + 10000 - runtimeClock.monotonicNow()));
  await driver.capture("app-9-10s");
  const connected = (text: string): boolean => !!text.trim() && !disconnected.test(text);
  try {
    await waitFor(
      screen,
      "automatic reconnection",
      connected,
      Math.max(0, start + 45000 - runtimeClock.monotonicNow()),
    );
  } finally {
    await driver.capture(
      runtimeClock.monotonicNow() - start >= 45000 ? "app-9-45s" : "app-9-observation",
    );
  }
  await echo(screen, "post" + requestIdentity().slice(-12));
  await driver.capture("app-9-recovered");
}

async function runWalk(state: ReadyState, evidence: string, scripts: string): Promise<WalkReport> {
  let driver: Driver | undefined;
  const first = "first" + requestIdentity().slice(-12);
  const second = "second" + requestIdentity().slice(-12);
  const folder = state.addresses.macs[0].folder;
  const elapsed = (start: number): number => (runtimeClock.monotonicNow() - start) / 1000;
  try {
    return await walkRows(
      async (step) => {
        if (step === 1) {
          const start = runtimeClock.monotonicNow();
          driver = await launchDriver(state, evidence, scripts);
          await waitFor(
            driver.screen,
            "chat list",
            (text) => /Sessions F6|Enter switch|Show archived/u.test(text),
            25000,
          );
          const seconds = elapsed(start);
          await driver.capture("app-1-list");
          return { observed: "chat list visible", seconds };
        }
        const { liveClaude, liveAntigravity, liveCodex } = state.addresses;
        if (step === 3 && !liveAntigravity)
          return { status: "notRun", observed: "Antigravity test account not configured" };
        if (step === 4 && !liveCodex)
          return { status: "notRun", observed: "Codex debug proxy not configured" };
        if (step === 6 && !liveAntigravity && !liveClaude)
          return { status: "notRun", observed: "No vision provider configured" };
        if ([2, 5, 7, 8, 9].includes(step) && !liveClaude)
          return { status: "notRun", observed: "Claude test account not configured" };
        if (!driver) throw new Error("app did not launch");
        if (realpathSync(folder) !== join(realpathSync(state.stateDirectory), "mac-a-work"))
          throw new Error("expected the preview Mac A work folder");
        const { screen } = driver;
        switch (step) {
          case 2:
            await newChat(screen, folder, first, true);
            await driver.capture("app-2-claude");
            return { observed: "first prompt and reply both visible" };
          case 3:
          case 4:
            return providerChat(driver, folder, step === 3 ? "Antigravity" : "Codex");
          case 5: {
            await newChat(screen, folder, second, false);
            const start = runtimeClock.monotonicNow();
            await switchChat(screen, first);
            await switchChat(screen, second);
            const seconds = elapsed(start);
            await driver.capture("app-5-switch");
            return { observed: "both transcripts visible after switching", seconds };
          }
          case 6:
            return readPictures(driver, folder, evidence, !!liveAntigravity);
          case 7:
            await startSession(screen, folder);
            await selectMode(screen, "Manual");
            await approval(driver, folder, true);
            await approval(driver, folder, false);
            return { observed: "allowed file contained its tag and declined file was absent" };
          case 8:
            return answerQuestions(driver, folder);
          case 9:
            await observeRestart(driver, state, folder);
            return { observed: "reconnected without keys and echoed the post-restart prompt" };
          default:
            throw new Error("unexpected step");
        }
      },
      async (step) => {
        if (!driver) return undefined;
        const lastScreen = driver.screen.raw().trimEnd();
        try {
          await driver.capture("app-" + step + "-failure");
          return lastScreen;
        } finally {
          driver.screen.send("Escape");
          await runtimeClock.delay(100);
          driver.screen.send("Escape");
          await runtimeClock.delay(100);
        }
      },
    );
  } finally {
    await driver?.screen.stop();
  }
}

if (import.meta.main) {
  const text = { type: "string" } as const;
  const { values } = parseArgs({
    options: { "state-dir": text, evidence: text, "tui-scripts-dir": text },
  });
  const state = loadState(required(values["state-dir"], "state-dir"));
  if (state.phase !== "ready") throw new Error("preview is not ready");
  const evidence = required(values.evidence, "evidence");
  const report = await runWalk(
    state,
    evidence,
    required(values["tui-scripts-dir"], "tui-scripts-dir"),
  );
  const json = JSON.stringify(report, null, 2) + "\n";
  writeFileSync(join(evidence, "app-walk.json"), json, { mode: 0o600 });
  process.stdout.write(json);
}
