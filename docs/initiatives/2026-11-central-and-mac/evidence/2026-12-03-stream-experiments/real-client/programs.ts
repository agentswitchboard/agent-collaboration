// Scripted load programs for the client-load experiment. Each one drives the real screen through
// the in-process shim and records what it sent and when, so a separate pane poller can be compared
// against it. All text is synthetic: numbered tokens such as `s0000042z`, so missing or duplicated
// text is visible on a captured pane.
import { writeFileSync } from "node:fs";
import { join } from "node:path";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type JsonObject = { [key: string]: Json };

export type ProgramSpec =
  | { kind: "open"; holdMs?: number }
  | { kind: "deltas"; rate: number; chunkBytes: number; durationMs: number }
  | { kind: "snapshots"; intervalMs: number; bytesPerSecond: number; durationMs: number; textStarted: boolean }
  | {
      kind: "mixed";
      rate: number;
      chunkBytes: number;
      phaseMs: [number, number, number];
      /** Send the whole text so far after the gap. False = control: the dropped text is never resent. */
      snapshotAfterGap: boolean;
      /** Resume deltas this many tokens before the snapshot's end (text the snapshot already carried). */
      overlapTokens: number;
    }
  | { kind: "toolLate" }
  | { kind: "multiblock"; secondBlockStarted: boolean }
  | { kind: "stale" }
  | { kind: "pageup"; targetMessages: number; keyIntervalMs?: number }
  | { kind: "home" };

export interface ProgramContext {
  readonly out: string;
  epochNow(): number;
  sleep(ms: number): Promise<void>;
  waitFor(predicate: () => boolean, timeout: number, interval?: number): Promise<boolean>;
  trace(event: Record<string, unknown>): void;
  sample(label?: string): void;
  sendEvent(type: string, data: JsonObject, quiet?: boolean): void;
  capture(label: string): string;
  keys(...keys: string[]): void;
  readonly pages: { requests: number; messagesServed: number; oldestServedIndex: number };
  readonly emitted: { events: number; bytes: number; shimMs: number };
  totalMessages(): number;
  readonly model: JsonObject;
}

const LIVE_ASSISTANT = "msg_live_asst_01";
const tokens = { input: 2500, output: 500, reasoning: 100, cache: { read: 1000, write: 0 } };
const pad = (value: number, width: number): string => String(value).padStart(width, "0");

// ---- Numbered-token text -------------------------------------------------------------------------
interface TokenText {
  readonly letter: string;
  readonly text: string;
  /** ends[k] = offset just past token number k+1. */
  readonly ends: number[];
  /** starts[k] = offset where token number k+1 begins. */
  readonly starts: number[];
}
export const tokenOf = (letter: string, number: number): string => `${letter}${pad(number, 7)}z`;
function tokenText(letter: string, minimumBytes: number, minimumTokens = 0): TokenText {
  const parts: string[] = [];
  const ends: number[] = [];
  const starts: number[] = [];
  let length = 0;
  for (let number = 1; length < minimumBytes || number <= minimumTokens; number++) {
    const token = tokenOf(letter, number);
    starts.push(length);
    length += token.length;
    ends.push(length);
    const separator = number % 48 === 0 ? "\n\n" : " ";
    parts.push(token, separator);
    length += separator.length;
  }
  return { letter, text: parts.join("").trimEnd(), ends, starts };
}
/** How many whole tokens lie inside the first `bytes` bytes. */
function tokensWithin(source: TokenText, bytes: number): number {
  let low = 0;
  let high = source.ends.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (source.ends[middle]! <= bytes) low = middle + 1;
    else high = middle;
  }
  return low;
}

// ---- Turn helpers ----------------------------------------------------------------------------------
function beginTurn(context: ProgramContext, assistant = LIVE_ASSISTANT): void {
  context.sendEvent("session.execution.started", {});
  context.sendEvent("session.step.started", {
    assistantMessageID: assistant,
    agent: "fixture",
    model: context.model,
    started: Date.now(),
  });
}
function endTurn(context: ProgramContext, assistant = LIVE_ASSISTANT): void {
  context.sendEvent("session.step.ended", { assistantMessageID: assistant, finish: "stop", cost: 0.01, tokens });
  context.sendEvent("session.execution.succeeded", {});
}
const textStarted = (context: ProgramContext, ordinal = 0): void =>
  context.sendEvent("session.text.started", { assistantMessageID: LIVE_ASSISTANT, ordinal });
/** Whole-text replacement. Returns the record the analysis compares the pane against. */
function sendWholeText(context: ProgramContext, source: TokenText, bytes: number, ordinal = 0, label?: string): SnapshotRecord {
  context.sendEvent(
    "session.text.ended",
    { assistantMessageID: LIVE_ASSISTANT, ordinal, text: source.text.slice(0, bytes) },
    true,
  );
  const record = { at: context.epochNow(), bytes, tokens: tokensWithin(source, bytes), label };
  context.trace({ kind: "whole-text", letter: source.letter, ordinal, ...record });
  return record;
}
interface SnapshotRecord {
  readonly at: number;
  readonly bytes: number;
  readonly tokens: number;
  readonly label?: string;
}

interface DeltaStats {
  readonly events: number;
  readonly bytes: number;
  readonly startedAt: number;
  readonly endedAt: number;
  readonly eventsPerSecond: number[];
  readonly worstBurst: number;
}
/**
 * Sends text[fromByte, toByte) as fixed-size deltas at `rate` events a second. The emitter shares
 * the screen's thread, so when the screen blocks the loop the owed events go out in one burst
 * afterwards; `worstBurst` records the largest such burst.
 */
async function streamDeltas(
  context: ProgramContext,
  source: TokenText,
  range: { fromByte: number; toByte: number },
  pace: { rate: number; chunkBytes: number },
  sendTimes: number[],
  ordinal = 0,
): Promise<DeltaStats> {
  const total = Math.ceil((range.toByte - range.fromByte) / pace.chunkBytes);
  const startedAt = context.epochNow();
  const started = performance.now();
  const eventsPerSecond: number[] = [];
  let sent = 0;
  let worstBurst = 0;
  let nextToken = tokensWithin(source, range.fromByte);
  while (sent < total) {
    const elapsed = performance.now() - started;
    const due = Math.min(total, Math.floor((elapsed * pace.rate) / 1000) + 1);
    const burst = due - sent;
    worstBurst = Math.max(worstBurst, burst);
    while (sent < due) {
      const from = range.fromByte + sent * pace.chunkBytes;
      const to = Math.min(range.toByte, from + pace.chunkBytes);
      context.sendEvent(
        "session.text.delta",
        { assistantMessageID: LIVE_ASSISTANT, ordinal, delta: source.text.slice(from, to) },
        true,
      );
      sent++;
      const now = context.epochNow();
      while (nextToken < source.ends.length && source.ends[nextToken]! <= to) sendTimes[nextToken++] = now;
      const second = Math.floor(elapsed / 1000);
      eventsPerSecond[second] = (eventsPerSecond[second] ?? 0) + 1;
    }
    await context.sleep(1);
  }
  return {
    events: sent,
    bytes: range.toByte - range.fromByte,
    startedAt,
    endedAt: context.epochNow(),
    eventsPerSecond,
    worstBurst,
  };
}

/** Pages up through the transcript, saving each pane, until `stopText` is on screen. */
async function sweepUp(context: ProgramContext, label: string, stopText: string, maximumPages = 600): Promise<void> {
  let previous = "";
  let unchanged = 0;
  for (let page = 0; page < maximumPages; page++) {
    const pane = context.capture(`${label}-${pad(page, 3)}`);
    if (pane.includes(stopText)) {
      context.trace({ kind: "sweep-complete", label, pages: page + 1 });
      return;
    }
    // The top of the transcript without the stop text: nothing more to find.
    unchanged = pane === previous ? unchanged + 1 : 0;
    previous = pane;
    if (unchanged >= 4) {
      context.trace({ kind: "sweep-reached-top-without-stop-text", label, pages: page + 1 });
      return;
    }
    context.keys("PageUp");
    await context.sleep(170);
  }
  context.trace({ kind: "sweep-gave-up", label, pages: maximumPages });
}

function writeStreamRecord(context: ProgramContext, record: Record<string, unknown>): void {
  writeFileSync(join(context.out, "stream.json"), JSON.stringify(record));
}

// ---- A: open ---------------------------------------------------------------------------------------
async function open(spec: Extract<ProgramSpec, { kind: "open" }>, context: ProgramContext): Promise<void> {
  await context.sleep(spec.holdMs ?? 4000);
  context.sample("opened");
  context.capture("opened");
  Bun.gc(true);
  context.sample("opened-after-gc");
}

// ---- B: live text as deltas ------------------------------------------------------------------------
async function deltas(spec: Extract<ProgramSpec, { kind: "deltas" }>, context: ProgramContext): Promise<void> {
  const source = tokenText("s", (spec.rate * spec.chunkBytes * spec.durationMs) / 1000);
  const sendTimes: number[] = [];
  await context.sleep(1500);
  context.sample("idle-start");
  await context.sleep(2000);
  context.sample("stream-start");
  beginTurn(context);
  textStarted(context);
  const stats = await streamDeltas(context, source, { fromByte: 0, toByte: source.text.length }, spec, sendTimes);
  context.sample("stream-end");
  context.trace({ kind: "mark", name: "deltas-done", ...stats });
  // The screen now holds only what the deltas built. Give it time to draw, then keep that pane.
  await context.sleep(2000);
  context.sample("settled");
  context.capture("before-ended");
  const final = sendWholeText(context, source, source.text.length, 0, "final");
  endTurn(context);
  await context.sleep(1500);
  context.capture("final");
  writeStreamRecord(context, {
    kind: "deltas",
    letter: "s",
    tokens: source.ends.length,
    textBytes: source.text.length,
    sendTimes,
    stats,
    snapshots: [final],
  });
  await sweepUp(context, "sweep", tokenOf("s", 1));
}

// ---- C: whole-text replacements only -----------------------------------------------------------------
async function snapshots(spec: Extract<ProgramSpec, { kind: "snapshots" }>, context: ProgramContext): Promise<void> {
  const source = tokenText("s", (spec.bytesPerSecond * spec.durationMs) / 1000);
  const records: SnapshotRecord[] = [];
  await context.sleep(1500);
  context.sample("idle-start");
  await context.sleep(1000);
  context.sample("stream-start");
  beginTurn(context);
  if (spec.textStarted) textStarted(context);
  const started = performance.now();
  for (let index = 1; ; index++) {
    const due = started + index * spec.intervalMs;
    while (performance.now() < due) await context.sleep(Math.min(5, Math.max(1, due - performance.now())));
    const elapsed = performance.now() - started;
    const bytes = Math.min(source.text.length, Math.floor((elapsed * spec.bytesPerSecond) / 1000));
    records.push(sendWholeText(context, source, bytes, 0, `step-${index}`));
    // Slow cadences leave room to keep one pane per step without disturbing the next send.
    if (spec.intervalMs >= 500) {
      await context.sleep(Math.min(350, spec.intervalMs / 2));
      context.capture(`step-${pad(index, 3)}`);
    }
    if (bytes >= source.text.length) break;
  }
  context.sample("stream-end");
  await context.sleep(2000);
  context.sample("settled");
  context.capture("before-final");
  records.push(sendWholeText(context, source, source.text.length, 0, "final"));
  endTurn(context);
  await context.sleep(1500);
  context.capture("final");
  writeStreamRecord(context, {
    kind: "snapshots",
    letter: "s",
    tokens: source.ends.length,
    textBytes: source.text.length,
    sendTimes: [],
    snapshots: records,
  });
  await sweepUp(context, "sweep", tokenOf("s", 1));
}

// ---- C: deltas, a gap, the whole text so far, more deltas ----------------------------------------------
async function mixed(spec: Extract<ProgramSpec, { kind: "mixed" }>, context: ProgramContext): Promise<void> {
  const bytesPerSecond = spec.rate * spec.chunkBytes;
  const [before, gap, after] = spec.phaseMs;
  const source = tokenText("s", (bytesPerSecond * (before + gap + after)) / 1000);
  const sendTimes: number[] = [];
  const records: SnapshotRecord[] = [];
  // Phase boundaries sit on token boundaries so a capture shows whole tokens only.
  const firstEnd = source.starts[tokensWithin(source, (bytesPerSecond * before) / 1000)]!;
  const gapEndToken = tokensWithin(source, (bytesPerSecond * (before + gap)) / 1000);
  const gapEnd = source.starts[gapEndToken]!;
  const resumeFrom = source.starts[gapEndToken - spec.overlapTokens]!;
  await context.sleep(1500);
  beginTurn(context);
  textStarted(context);
  const first = await streamDeltas(context, source, { fromByte: 0, toByte: firstEnd }, spec, sendTimes);
  context.trace({ kind: "mark", name: "gap-start", droppedFromByte: firstEnd, droppedToByte: gapEnd, droppedTokens: [tokensWithin(source, firstEnd) + 1, gapEndToken] });
  await context.sleep(gap / 2);
  context.capture("in-gap");
  await context.sleep(gap / 2);
  if (spec.snapshotAfterGap) records.push(sendWholeText(context, source, gapEnd, 0, "after-gap"));
  context.trace({ kind: "mark", name: "resume", resumeFromByte: resumeFrom, resumeFromToken: tokensWithin(source, resumeFrom) + 1 });
  const second = await streamDeltas(context, source, { fromByte: resumeFrom, toByte: source.text.length }, spec, sendTimes);
  await context.sleep(2000);
  context.capture("before-final");
  // The whole delta-built transcript, before the final replacement can repair it.
  await sweepUp(context, "sweep-before-final", tokenOf("s", 1));
  context.keys("End");
  await context.sleep(600);
  records.push(sendWholeText(context, source, source.text.length, 0, "final"));
  endTurn(context);
  await context.sleep(1500);
  context.capture("final");
  writeStreamRecord(context, {
    kind: "mixed",
    letter: "s",
    tokens: source.ends.length,
    textBytes: source.text.length,
    sendTimes,
    stats: { first, second },
    dropped: spec.snapshotAfterGap ? [] : [tokensWithin(source, firstEnd) + 1, gapEndToken],
    repeated: spec.overlapTokens > 0 ? [gapEndToken - spec.overlapTokens + 1, gapEndToken] : [],
    snapshots: records,
  });
  await sweepUp(context, "sweep", tokenOf("s", 1));
}

// ---- C: a finished tool delivered late, three events back to back ---------------------------------------
async function toolLate(context: ProgramContext): Promise<void> {
  const source = tokenText("s", 0, 12);
  await context.sleep(1500);
  beginTurn(context);
  textStarted(context);
  sendWholeText(context, source, source.text.length, 0, "before-tool");
  await context.sleep(800);
  context.capture("1-before-tool");
  // Same tick, so the three events reach the screen in one 10 ms batch.
  const tool = { assistantMessageID: LIVE_ASSISTANT, id: "call_late_0001" };
  context.sendEvent("session.tool.input.started", { ...tool, name: "shell" });
  context.sendEvent("session.tool.called", {
    ...tool,
    input: { command: "echo LATETOOLCOMMAND", description: "Late tool" },
    executed: false,
  });
  context.sendEvent("session.tool.success", {
    ...tool,
    content: [{ type: "text", text: "LATETOOLOUTPUT line one\nLATETOOLOUTPUT line two" }],
    metadata: { status: "exited", truncated: false, exit: 0 },
    executed: false,
  });
  await context.sleep(1200);
  context.capture("2-after-late-tool-turn-running");
  // Control: the same finished tool without its first event.
  const orphan = { assistantMessageID: LIVE_ASSISTANT, id: "call_late_0002" };
  context.sendEvent("session.tool.called", {
    ...orphan,
    input: { command: "echo ORPHANTOOLCOMMAND", description: "No input.started" },
    executed: false,
  });
  context.sendEvent("session.tool.success", {
    ...orphan,
    content: [{ type: "text", text: "ORPHANTOOLOUTPUT" }],
    metadata: { status: "exited", truncated: false, exit: 0 },
    executed: false,
  });
  await context.sleep(1200);
  context.capture("3-after-orphan-control");
  endTurn(context);
  await context.sleep(1500);
  context.capture("4-final");
}

// ---- C: two text blocks around a tool, whole-text replacements only ---------------------------------------
async function multiblock(spec: Extract<ProgramSpec, { kind: "multiblock" }>, context: ProgramContext): Promise<void> {
  const firstBlock = tokenText("b", 0, 30);
  const secondBlock = tokenText("c", 0, 30);
  await context.sleep(1500);
  beginTurn(context);
  textStarted(context, 0);
  for (const fraction of [0.3, 0.6, 1]) {
    sendWholeText(context, firstBlock, firstBlock.ends[Math.floor(30 * fraction) - 1]!, 0, `first-${fraction}`);
    await context.sleep(400);
  }
  context.capture("1-first-block");
  const tool = { assistantMessageID: LIVE_ASSISTANT, id: "call_between_0001" };
  context.sendEvent("session.tool.input.started", { ...tool, name: "shell" });
  context.sendEvent("session.tool.called", { ...tool, input: { command: "echo BETWEENBLOCKS" }, executed: false });
  context.sendEvent("session.tool.success", {
    ...tool,
    content: [{ type: "text", text: "BETWEENOUTPUT" }],
    metadata: { status: "exited", truncated: false, exit: 0 },
    executed: false,
  });
  await context.sleep(600);
  context.capture("2-after-tool");
  if (spec.secondBlockStarted) textStarted(context, 1);
  for (const fraction of [0.3, 0.6, 1]) {
    sendWholeText(context, secondBlock, secondBlock.ends[Math.floor(30 * fraction) - 1]!, 1, `second-${fraction}`);
    await context.sleep(400);
  }
  context.capture("3-second-block");
  endTurn(context);
  await context.sleep(1500);
  context.capture("4-final");
}

// ---- C: an older whole text arriving after newer text -------------------------------------------------
async function stale(context: ProgramContext): Promise<void> {
  const source = tokenText("s", 0, 160);
  const sendTimes: number[] = [];
  const pace = { rate: 100, chunkBytes: 9 };
  await context.sleep(1500);
  beginTurn(context);
  textStarted(context);
  sendWholeText(context, source, source.starts[100]!, 0, "tokens-1-100");
  await streamDeltas(context, source, { fromByte: source.starts[100]!, toByte: source.starts[120]! }, pace, sendTimes);
  await context.sleep(800);
  context.capture("1-tokens-1-120");
  sendWholeText(context, source, source.starts[50]!, 0, "stale-tokens-1-50");
  await context.sleep(800);
  context.capture("2-after-stale-whole-text");
  await streamDeltas(context, source, { fromByte: source.starts[120]!, toByte: source.starts[140]! }, pace, sendTimes);
  await context.sleep(800);
  context.capture("3-after-more-deltas");
  sendWholeText(context, source, source.text.length, 0, "final");
  endTurn(context);
  await context.sleep(1500);
  context.capture("4-final");
}

// ---- D: page older history with PageUp ------------------------------------------------------------------
async function pageUp(spec: Extract<ProgramSpec, { kind: "pageup" }>, context: ProgramContext): Promise<void> {
  await context.sleep(4000);
  context.sample("opened");
  context.capture("opened");
  let lastServed = context.pages.messagesServed;
  let lastProgress = performance.now();
  let keysSent = 0;
  while (context.pages.messagesServed < spec.targetMessages && context.pages.oldestServedIndex > 0) {
    context.keys("PageUp");
    keysSent++;
    await context.sleep(spec.keyIntervalMs ?? 50);
    if (context.pages.messagesServed !== lastServed) {
      lastServed = context.pages.messagesServed;
      lastProgress = performance.now();
    } else if (performance.now() - lastProgress > 30_000) {
      context.trace({ kind: "pageup-stalled", messagesServed: lastServed, keysSent });
      context.capture("stalled");
      break;
    }
  }
  context.trace({ kind: "mark", name: "pageup-target", messagesServed: context.pages.messagesServed, keysSent });
  await context.sleep(3000);
  context.sample("loaded");
  context.capture("loaded");
  Bun.gc(true);
  await context.sleep(500);
  context.sample("loaded-after-gc");
  await returnToBottom(context);
}

/** Jumps back to the newest message, to see whether memory taken by older history comes back. */
async function returnToBottom(context: ProgramContext): Promise<void> {
  context.keys("End");
  await context.sleep(4000);
  context.capture("returned-to-bottom");
  Bun.gc(true);
  await context.sleep(500);
  context.sample("returned-to-bottom-after-gc");
}

// ---- D: the Home key loads every older message at once ---------------------------------------------------
async function home(context: ProgramContext): Promise<void> {
  await context.sleep(4000);
  context.sample("opened");
  context.capture("opened");
  context.keys("Home");
  context.trace({ kind: "mark", name: "home-pressed" });
  const reached = await context.waitFor(() => context.pages.oldestServedIndex <= 0, 180_000, 50);
  context.trace({ kind: "mark", name: "home-all-served", reached, messagesServed: context.pages.messagesServed });
  await context.sleep(5000);
  context.sample("loaded");
  context.capture("loaded");
  Bun.gc(true);
  await context.sleep(500);
  context.sample("loaded-after-gc");
  await returnToBottom(context);
}

export async function runProgram(spec: ProgramSpec, context: ProgramContext): Promise<void> {
  switch (spec.kind) {
    case "open":
      return open(spec, context);
    case "deltas":
      return deltas(spec, context);
    case "snapshots":
      return snapshots(spec, context);
    case "mixed":
      return mixed(spec, context);
    case "toolLate":
      return toolLate(context);
    case "multiblock":
      return multiblock(spec, context);
    case "stale":
      return stale(context);
    case "pageup":
      return pageUp(spec, context);
    case "home":
      return home(context);
  }
}
