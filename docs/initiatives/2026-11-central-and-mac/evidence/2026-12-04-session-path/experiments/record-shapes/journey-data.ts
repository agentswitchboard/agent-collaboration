import assert from "node:assert/strict";
import { createHash } from "node:crypto";

export const shapes = ["log", "rows", "tail", "provider"] as const;
export type Shape = typeof shapes[number];
export type ItemKind = "message" | "tool" | "permission" | "summary";
export type ItemState = "open" | "finished" | "asked" | "answered" | "removed" | "interrupted";
export type Operation = "set" | "append" | "finish" | "remove" | "ask" | "answer" | "interrupt";
export type PhaseName = "seed" | "progress" | "finish" | "revert" | "compact" | "last-ten";

export interface Fact {
  readonly version: number;
  readonly itemId: string;
  readonly place: number;
  readonly kind: ItemKind;
  readonly operation: Operation;
  readonly state: ItemState;
  readonly body: string;
  readonly partCount: number;
}

export interface Item {
  readonly itemId: string;
  readonly place: number;
  readonly kind: ItemKind;
  readonly state: ItemState;
  readonly body: string;
  readonly partCount: number;
  readonly version: number;
}

export interface Phase {
  readonly name: PhaseName;
  readonly facts: readonly Fact[];
}

export const initialItems = 2_000;
export const missedDistances = [10, 1_000, 50_000] as const;
export const finalVersion = initialItems + 50_000;
export const finishingTool = 1_602;
export const liveMessage = 1_600;
export const permissionItem = 2_001;
export const summaryItem = 2_002;
export const pendingActionId = fixtureId(200_001);
export const uncertainActionId = fixtureId(200_002);
export const recordId = fixtureId(100_001);
export const replacementRecordId = fixtureId(100_002);
export const sessionId = fixtureId(100_000);
export const liveOnlySuffix = "UNSAVED-VOLATILE-SUFFIX";
export const searchTerm = "nightsearchneedle";

export function fixtureId(counter: number): string {
  // Synthetic UUIDv7 values at a fixed specimen time, with unique fixture-local suffixes.
  return `018f22ab-9300-7000-8000-${counter.toString(16).padStart(12, "0")}`;
}

export function sha256(data: string): string {
  return createHash("sha256").update(data).digest("hex");
}

function toolPiece(ordinal: number): string {
  return `| tool progress ${ordinal.toString().padStart(5, "0")} é`;
}

export function createJourney(): Phase[] {
  let version = 0;
  const phases: Phase[] = [];
  const knownToolText = new Map<number, string>();
  function fact(place: number, kind: ItemKind, operation: Operation, state: ItemState,
    body: string, partCount = 1, identityPlace = place): Fact {
    version += 1;
    return { version, itemId: fixtureId(identityPlace), place, kind, operation, state, body, partCount };
  }

  const seed: Fact[] = [];
  for (let place = 1; place <= initialItems; place += 1) {
    if (place > 1_600) {
      const body = `Tool ${place} started | ${"generated tool input ".repeat(8)}`;
      knownToolText.set(place, body);
      seed.push(fact(place, "tool", "set", "open", body, 2));
      continue;
    }
    const body = place === liveMessage ? "Saved assistant prefix." :
      `${place === 1 ? searchTerm : "generated message"} ${place} | ${"synthetic message content ".repeat((place % 8) + 4)}`;
    seed.push(fact(place, "message", "set", place === liveMessage ? "open" : "finished", body, place === 100 ? 2 : 1));
  }
  phases.push({ name: "seed", facts: seed });

  const revertCount = 40;
  const compactCount = 20;
  const earlyFinishes = 399;
  const progressCount = 50_000 - earlyFinishes - revertCount - compactCount - 1 - 10;
  const progress: Fact[] = [];
  for (let ordinal = 1; ordinal <= progressCount; ordinal += 1) {
    // The first tool receives exactly 200 pre-finish revisions. The rest rotate over the other 399.
    const place = ordinal <= 200 ? 1_601 : 1_602 + ((ordinal - 201) % 399);
    const piece = toolPiece(ordinal);
    knownToolText.set(place, knownToolText.get(place) + piece);
    progress.push(fact(place, "tool", "append", "open", piece, 2));
  }
  phases.push({ name: "progress", facts: progress });

  function finishTool(place: number): Fact {
    const body = knownToolText.get(place);
    assert(body !== undefined);
    return fact(place, "tool", "finish", "finished", body + " | finished.", 2);
  }
  const finish: Fact[] = [];
  for (let place = 1_601; place <= 2_000; place += 1) {
    if (place !== finishingTool) finish.push(finishTool(place));
  }
  phases.push({ name: "finish", facts: finish });

  const revert: Fact[] = [];
  for (let place = 1_961; place <= 2_000; place += 1) {
    revert.push(fact(place, "tool", "remove", "removed", "", 0));
  }
  phases.push({ name: "revert", facts: revert });

  const compact: Fact[] = [];
  for (let place = 1; place <= 20; place += 1) {
    compact.push(fact(place, "message", "remove", "removed", "", 0));
  }
  compact.push(fact(0, "summary", "set", "finished", "Summary of first twenty synthetic items.", 1, summaryItem));
  phases.push({ name: "compact", facts: compact });

  const ending: Fact[] = [];
  function appendLastToolPiece(ordinal: number): void {
    const piece = toolPiece(ordinal);
    knownToolText.set(finishingTool, knownToolText.get(finishingTool) + piece);
    ending.push(fact(finishingTool, "tool", "append", "open", piece, 2));
  }
  appendLastToolPiece(progressCount + 1);
  appendLastToolPiece(progressCount + 2);
  ending.push(fact(permissionItem, "permission", "ask", "asked", "Permission for synthetic operation."));
  ending.push(fact(permissionItem, "permission", "answer", "answered", "Permission answered."));
  appendLastToolPiece(progressCount + 3);
  ending.push(finishTool(finishingTool));
  ending.push(fact(2_003, "tool", "set", "open", "Transient synthetic tool.", 2));
  ending.push(fact(2_003, "tool", "append", "open", "Transient output.", 2));
  ending.push(fact(2_003, "tool", "remove", "removed", "", 0));
  ending.push(fact(100, "message", "set", "finished", `Late edit with ${searchTerm}.`, 1));
  phases.push({ name: "last-ten", facts: ending });
  assert.equal(version, finalVersion);
  return phases;
}

export function foldFact(items: Map<string, Item>, fact: Fact): void {
  const prior = items.get(fact.itemId);
  if (fact.operation === "append" || fact.operation === "interrupt") {
    assert(prior?.state === "open", `No open item for ${fact.operation} at ${fact.version}`);
  }
  const body = fact.operation === "append" ? (prior?.body ?? "") + fact.body :
    fact.operation === "interrupt" ? prior?.body ?? "" : fact.body;
  items.set(fact.itemId, {
    itemId: fact.itemId, place: fact.place, kind: fact.kind, state: fact.state,
    body, partCount: fact.partCount, version: fact.version,
  });
}

export function visibleItems(items: Iterable<Item>): Item[] {
  return [...items].filter(item => item.state !== "removed")
    .sort((left, right) => left.place - right.place || left.itemId.localeCompare(right.itemId));
}

export function viewHash(items: Iterable<Item>): string {
  return sha256(JSON.stringify(visibleItems(items)));
}

export function checkFinalView(items: ReadonlyMap<string, Item>): void {
  const visible = visibleItems(items.values());
  assert.equal(visible.length, 1_942);
  assert.equal(visible[0]?.itemId, fixtureId(summaryItem));
  for (let ordinal = 1; ordinal <= 20; ordinal += 1) {
    assert(!visible.some(item => item.itemId === fixtureId(ordinal)), "compacted row survived");
  }
  for (let ordinal = 1_961; ordinal <= 2_000; ordinal += 1) {
    assert(!visible.some(item => item.itemId === fixtureId(ordinal)), "reverted row survived");
  }
  const firstTool = items.get(fixtureId(1_601));
  assert.equal(firstTool?.body.match(/tool progress/g)?.length, 200);
  assert.equal(firstTool?.state, "finished");
  assert.equal(items.get(fixtureId(finishingTool))?.state, "finished");
  assert.equal(items.get(fixtureId(permissionItem))?.state, "answered");
  assert.equal(items.get(fixtureId(liveMessage))?.body, "Saved assistant prefix.");
  assert.equal(items.get(fixtureId(100))?.partCount, 1);
  assert(!visible.some(item => item.itemId === fixtureId(2_003)), "transient row survived");
}
