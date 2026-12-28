import fs, { lstatSync, mkdirSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { pathToFileURL } from "node:url";
import { runtimeClock } from "../observations/runtime/runtime-plan.ts";
import { signedBinary } from "./preview-build.ts";
import type { Binary, ReadyState } from "./preview-schemas.ts";

export interface Screen {
  flat(): string;
  raw(): string;
  send(...keys: string[]): void;
  type(text: string): Promise<void>;
  command(name: string): Promise<void>;
  stop(): Promise<void>;
}
interface PendingCapture {
  readonly checkpoint: string;
  readonly bytes: Uint8Array;
  readonly grid: { readonly columns: number; readonly rows: number };
}
interface JourneyRig {
  launchNativeScreen(options: {
    readonly artifacts: { readonly relay: Binary; readonly ui: Binary };
    readonly socket: string;
    readonly evidence: string;
    readonly grid: "120x36";
    readonly alive: () => void;
  }): Promise<Screen>;
  takeCapture(screen: Screen, checkpoint: string, live?: boolean): Promise<PendingCapture>;
}

export class BlankPicture extends Error {}
export interface Driver {
  screen: Screen;
  capture(name: string): Promise<void>;
}

export function validatePreviewPaths(
  stateDirectory: string,
  gatewaySocket: string,
  uiHome: string,
): void {
  const stateDir = fs.realpathSync(stateDirectory);
  // Bun on macOS cannot resolve a Unix socket with realpathSync.
  if (
    fs.realpathSync(dirname(gatewaySocket)) !== join(stateDir, "tui") ||
    basename(gatewaySocket) !== "gateway.sock" ||
    !lstatSync(gatewaySocket).isSocket() ||
    fs.realpathSync(uiHome) !== join(stateDir, "tui", "ui-home")
  )
    throw new Error("expected this preview's app socket and UI home");
}

export async function launchDriver(
  state: ReadyState,
  evidence: string,
  tuiScriptsDir: string,
): Promise<Driver> {
  const { tui } = state.addresses;
  if (!tui) throw new Error("expected this preview's app socket and UI home");
  validatePreviewPaths(state.stateDirectory, tui.gatewaySocket, tui.uiHome);
  const program = (name: string): Binary => {
    const binary = tui.binaries[name];
    if (!binary || signedBinary(binary.path).sha512 !== binary.sha512)
      throw new Error("missing or changed app program " + name);
    return binary;
  };
  const rig: JourneyRig = await import(
    pathToFileURL(join(tuiScriptsDir, "native-journey-rig.ts")).href
  );
  const folder = join(evidence, "app-captures");
  const uiEvidence = join(evidence, "app-ui");
  for (const dir of [folder, uiEvidence]) mkdirSync(dir, { recursive: true, mode: 0o700 });
  const artifacts = { relay: program("fixture-relay"), ui: program("agstui-ui") };
  const screen = await rig.launchNativeScreen({
    artifacts,
    socket: tui.gatewaySocket,
    evidence: uiEvidence,
    grid: "120x36",
    alive: () => {
      if (!lstatSync(tui.gatewaySocket).isSocket()) throw new Error("preview gateway socket lost");
    },
  });
  return {
    screen,
    async capture(name) {
      writeFileSync(join(folder, name + ".txt"), screen.raw(), { mode: 0o600 });
      if (!screen.flat().trim()) throw new BlankPicture(name + " was blank");
      try {
        const sourceHead = state.checkouts.tui?.commit;
        if (!sourceHead) throw new Error("missing app commit");
        const { chromePath } = await import(
          pathToFileURL(join(tuiScriptsDir, "native-journey-options.ts")).href
        );
        const chrome = chromePath({
          kind: "run",
          out: folder,
          mode: "core",
          idleSeconds: 0,
          screenshots: "auto",
        });
        if (!chrome) return;
        const { bytes, grid } = await rig.takeCapture(screen, name);
        const { renderOriginal } = await import(
          pathToFileURL(join(tuiScriptsDir, "wterm-original-capture.ts")).href
        );
        await renderOriginal({
          chrome,
          output: folder,
          checkpoint: name,
          sourceHead,
          binarySha512: artifacts.ui.sha512,
          columns: grid.columns,
          rows: grid.rows,
          bytes,
          grid,
        });
      } catch {
        process.stderr.write("PNG unavailable for " + name + "; saved text\n");
      }
    },
  };
}

export async function waitFor(
  screen: Screen,
  description: string,
  shown: (text: string) => boolean,
  ms = 10000,
): Promise<void> {
  const deadline = runtimeClock.monotonicNow() + ms;
  for (;;) {
    if (shown(screen.flat())) return;
    const left = deadline - runtimeClock.monotonicNow();
    if (left <= 0) throw new Error("timed out waiting for " + description);
    await runtimeClock.delay(Math.min(left, 100));
  }
}

export async function sendPrompt(screen: Screen, text: string): Promise<void> {
  await screen.type(text);
  await runtimeClock.delay(150);
  screen.send("Enter");
}

export async function echo(screen: Screen, nonce: string): Promise<void> {
  await sendPrompt(screen, "Reply with ONLY: " + nonce);
  await waitFor(screen, "prompt and answer", (text) => text.split(nonce).length >= 3, 45000);
}

export async function setFolder(screen: Screen, folder: string): Promise<void> {
  screen.send("F5");
  await waitFor(
    screen,
    "folder picker",
    (text) => text.includes("Folder") && text.includes("Type a folder"),
    15000,
  );
  for (let move = 0; move < 8; move++) {
    if (/[>┃]\s*Type a folder/u.test(screen.raw())) break;
    screen.send("Down");
    await runtimeClock.delay(80);
  }
  screen.send("Enter");
  await runtimeClock.delay(100);
  await screen.type(folder);
  screen.send("Enter");
  await waitFor(screen, "folder picker to close", (text) => !text.includes("Type a folder"));
  await runtimeClock.delay(250);
}

export async function selectHaiku(screen: Screen): Promise<void> {
  await screen.command("Switch model");
  await waitFor(
    screen,
    "model picker",
    (text) => text.includes("favorite ctrl+f") || text.includes("Select model"),
  );
  for (let move = 0; move < 16; move++) {
    const current = screen
      .raw()
      .split("\n")
      .find((line) => line.includes("┃") && /Haiku|Sonnet|Opus|Default|Fable|Auto/iu.test(line));
    if (current && /Haiku/iu.test(current)) break;
    screen.send("Down");
    await runtimeClock.delay(90);
    if (move === 15) {
      await screen.type("Haiku");
      await runtimeClock.delay(200);
    }
  }
  screen.send("Enter");
  await waitFor(screen, "model picker to close", (text) => !text.includes("favorite ctrl+f"));
  await runtimeClock.delay(250);
  if (screen.raw().includes("Select variant")) {
    screen.send("Enter");
    await waitFor(screen, "variant picker to close", (text) => !text.includes("Select variant"));
    await runtimeClock.delay(200);
  }
}

export async function selectMode(
  screen: Screen,
  target: "Manual" | "Auto" | "Accept edits",
): Promise<void> {
  await screen.command("Switch agent");
  await waitFor(
    screen,
    "agent picker",
    (text) =>
      text.includes("Select agent") || text.includes("Accept edits") || text.includes("Claude ·"),
  );
  await runtimeClock.delay(150);
  for (let move = 0; move < 12; move++) {
    screen.send("Up");
    await runtimeClock.delay(50);
  }
  const claudeHighlighted = (): boolean =>
    screen
      .raw()
      .split("\n")
      .find((line) => /┃\s{1,4}▪?\s*Claude ·/u.test(line))
      ?.includes(target) === true;
  for (let move = 0; move < 24 && !claudeHighlighted(); move++) {
    screen.send("Down");
    await runtimeClock.delay(70);
  }
  if (!claudeHighlighted()) {
    await screen.type(`Claude · ${target}`);
    await runtimeClock.delay(200);
    if (!claudeHighlighted()) throw new Error(`Agent picker did not highlight Claude · ${target}`);
  }
  screen.send("Enter");
  try {
    await waitFor(screen, "agent picker to close", (text) => !text.includes("Select agent"), 5000);
  } catch (error) {
    const timeout = "timed out waiting for agent picker to close";
    if (!(error instanceof Error) || error.message !== timeout) throw error;
  }
  await runtimeClock.delay(250);
}

export function sendApprovalDecision(screen: Screen, allow: boolean): void {
  screen.send("-l", allow ? "a" : "d");
}

export async function newChat(
  screen: Screen,
  folder: string,
  nonce: string,
  first: boolean,
): Promise<void> {
  if (first) {
    screen.send("Escape");
    await waitFor(screen, "chat list to close", (text) => !text.includes("Sessions F6"));
    await runtimeClock.delay(200);
  } else {
    await screen.command("New session");
    await runtimeClock.delay(250);
  }
  await setFolder(screen, folder);
  await selectMode(screen, "Auto");
  await selectHaiku(screen);
  await echo(screen, nonce);
}

/** The picker itself can show prompt text. */
export function transcriptShown(text: string, nonce: string): boolean {
  return !text.includes("Sessions F6") && text.split(nonce).length >= 3;
}
function sessionPickerLines(screen: Screen): string[] {
  const lines = screen.raw().split("\n");
  const header = lines.findIndex((line) => /Sessions\s+F6/u.test(line));
  if (header < 0) return [];
  const rows = lines.slice(header + 1);
  const footer = rows.findIndex((line) => line.includes("Enter switch"));
  return footer < 0 ? rows : rows.slice(0, footer);
}

export async function switchChat(screen: Screen, nonce: string): Promise<void> {
  screen.send("F6");
  await waitFor(screen, "chat picker", (text) => text.includes("Sessions F6"));
  await runtimeClock.delay(150);
  for (let move = 0; move < 8; move++) {
    const first = sessionPickerLines(screen).find((line) => line.trim());
    if (first?.trimStart().startsWith(">")) break;
    screen.send("Up");
    await runtimeClock.delay(40);
  }
  const needle = nonce.slice(0, 11).toLowerCase();
  const prefixVisible = sessionPickerLines(screen).some((line) =>
    line.toLowerCase().includes(needle),
  );
  for (let moves = 0; moves <= 10; moves++) {
    const highlightedLine = sessionPickerLines(screen).find((line) => /^\s*>/u.test(line));
    if (highlightedLine) {
      const matches = prefixVisible
        ? highlightedLine.toLowerCase().includes(needle)
        : moves > 0 && !/^\s*>\s*[0-9a-f]{8}\s+\[/iu.test(highlightedLine);
      if (matches) break;
    }
    if (moves === 10) {
      screen.send("Escape");
      throw new Error("chat picker did not highlight " + nonce);
    }
    screen.send("Down");
    await runtimeClock.delay(80);
  }
  screen.send("Enter");
  await waitFor(screen, "other chat transcript", (text) => transcriptShown(text, nonce), 15_000);
}
