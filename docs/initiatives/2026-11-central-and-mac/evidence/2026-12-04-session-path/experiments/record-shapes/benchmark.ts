import assert from "node:assert/strict";
import { appendFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { performance } from "node:perf_hooks";
import { ActionReceipts, checkOutcomes } from "./action-receipts.ts";
import {
  checkFinalView, createJourney, finalVersion, fixtureId, foldFact, liveMessage, missedDistances,
  permissionItem, searchTerm, viewHash,
} from "./journey-data.ts";
import type { Fact, Item, Phase, Shape } from "./journey-data.ts";
import { DeviceCopy, inspectResponse, SqliteRecord } from "./sqlite-record.ts";
import type { ReadStrategy } from "./sqlite-record.ts";

interface WritePhaseResult {
  readonly phase: string;
  readonly facts: number;
  readonly transactions: number;
  readonly walBytes: number;
  readonly walBytesPerFact: number;
  readonly sqliteMs: number;
  readonly transactionMedianMs: number;
  readonly transactionP99Ms: number;
  readonly checkpointMs: number;
}

interface ReturnResult {
  readonly gap: number;
  readonly savedGap: number;
  readonly mode: ReadStrategy;
  readonly response: string;
  readonly rowsOrEvents: number;
  readonly bytes: number;
  readonly deviceRequestBytes: number;
  readonly serverMedianMs: number;
  readonly applyMedianMs: number;
  readonly totalMedianMs: number;
  readonly totalMaxMs: number;
  readonly permissionOperations: readonly string[];
}

export interface BenchmarkResult {
  readonly shape: Shape;
  readonly savePolicy: SavePolicy;
  readonly logBodyReference: boolean;
  readonly batchSize: number;
  readonly factCount: number;
  readonly sqlite: string;
  readonly checkpointDiskBytes: number;
  readonly checkpointLiveBytes: number;
  readonly routerTranscriptBytes: number;
  readonly providerTranscriptBytes: number;
  readonly operationsBytes: number;
  readonly totalWalBytes: number;
  readonly progressWalBytesPerFact: number | null;
  readonly finishWalBytesPerFact: number;
  readonly readFloor: number;
  readonly reopenToViewMs: number;
  readonly cutHash: string;
  readonly read: readonly ReturnResult[];
  readonly write: readonly WritePhaseResult[];
}

export type SavePolicy = "save-progress" | "finish-only";

function committedJourney(savePolicy: SavePolicy): { phases: readonly Phase[]; stops: readonly number[] } {
  const source = createJourney();
  const sourceStops = missedDistances.map(gap => finalVersion - gap);
  const stopsBySource = new Map<number, number>();
  let committed = 0;
  const phases = source.map(phase => {
    const facts: Fact[] = [];
    for (const fact of phase.facts) {
      if (savePolicy === "save-progress" || fact.operation !== "append") {
        committed += 1;
        facts.push({ ...fact, version: committed });
      }
      if (sourceStops.includes(fact.version)) stopsBySource.set(fact.version, committed);
    }
    return { name: phase.name, facts };
  }).filter(phase => phase.facts.length > 0);
  return { phases, stops: sourceStops.map(sourceStop => {
    const stop = stopsBySource.get(sourceStop);
    assert(stop !== undefined);
    return stop;
  }) };
}

function percentile(values: readonly number[], rank: number): number {
  const sorted = [...values].sort((left, right) => left - right);
  const value = sorted[Math.max(0, Math.ceil(sorted.length * rank) - 1)];
  assert(value !== undefined);
  return value;
}

function* transactionGroups(phase: Phase, batchSize: number, stops: readonly number[]): Generator<readonly Fact[]> {
  if (phase.name === "revert" || phase.name === "compact") {
    yield phase.facts;
    return;
  }
  const size = phase.name === "last-ten" ? 1 : batchSize;
  let group: Fact[] = [];
  for (const fact of phase.facts) {
    group.push(fact);
    if (group.length === size || stops.includes(fact.version)) {
      yield group;
      group = [];
    }
  }
  if (group.length > 0) yield group;
}

function savePhase(
  phase: Phase, writer: SqliteRecord, reader: SqliteRecord, batchSize: number,
  stops: readonly number[], copies: Map<number, DeviceCopy>, expected: Map<string, Item>,
  operationPath: string,
): WritePhaseResult {
  const offset = writer.walBytes();
  const commits: number[] = [];
  for (const facts of transactionGroups(phase, batchSize, stops)) {
    const started = performance.now();
    writer.save(facts);
    commits.push(performance.now() - started);
    for (const fact of facts) foldFact(expected, fact);
    const end = writer.cut().through;
    if (stops.includes(end)) {
      const copy = new DeviceCopy();
      copy.install(reader.read(null));
      assert.equal(viewHash(copy.items.values()), viewHash(expected.values()), `source cut ${end}`);
      copies.set(end, copy);
    }
    if (phase.name === "last-ten" && facts.some(fact => fact.operation === "ask")) {
      const asked = new DeviceCopy();
      asked.install(reader.read(null));
      assert.equal(asked.items.get(fixtureId(permissionItem))?.state, "asked");
      // The operation outcome is authoritative before its separate transcript fact appears.
      const operations = new ActionReceipts(operationPath);
      operations.recordFixtureOutcomes();
      operations.close();
      checkOutcomes(operationPath);
      assert.equal(asked.items.get(fixtureId(permissionItem))?.state, "asked");
    }
    if (phase.name === "last-ten" && facts.some(fact => fact.operation === "answer")) {
      const answered = new DeviceCopy();
      answered.install(reader.read(null));
      assert.equal(answered.items.get(fixtureId(permissionItem))?.state, "answered");
    }
  }
  if (phase.name === "seed") assert.deepEqual(reader.search(searchTerm), [fixtureId(1)]);
  if (phase.name === "compact") assert.deepEqual(reader.search(searchTerm), []);
  const walBytes = writer.walBytes() - offset;
  const checkpointStart = performance.now();
  writer.checkpoint();
  const checkpointMs = performance.now() - checkpointStart;
  return { phase: phase.name, facts: phase.facts.length, transactions: commits.length, walBytes,
    walBytesPerFact: walBytes / phase.facts.length, sqliteMs: commits.reduce((sum, time) => sum + time, 0),
    transactionMedianMs: percentile(commits, 0.5), transactionP99Ms: percentile(commits, 0.99), checkpointMs };
}

function measureReturn(
  copy: DeviceCopy, reader: SqliteRecord, gap: number, mode: ReadStrategy, expectedHash: string,
  facts: readonly Fact[],
): ReturnResult {
  const sourcePosition = copy.position;
  assert(sourcePosition !== null);
  const through = facts.at(-1)?.version;
  assert(through !== undefined);
  const prepareTimes: number[] = [];
  const applyTimes: number[] = [];
  const totalTimes: number[] = [];
  let retained: ReturnType<typeof inspectResponse> | undefined;
  for (let repeat = 0; repeat < 5; repeat += 1) {
    const device = new DeviceCopy();
    device.items = copy.items;
    device.position = copy.position;
    const start = performance.now();
    const response = reader.read(device.position, mode);
    const encoded = performance.now();
    device.install(response);
    const installed = performance.now();
    prepareTimes.push(encoded - start);
    applyTimes.push(installed - encoded);
    totalTimes.push(installed - start);
    assert.equal(device.position?.through, through);
    assert.equal(viewHash(device.items.values()), expectedHash, `return gap ${gap} via ${mode}`);
    checkFinalView(device.items);
    retained = inspectResponse(response);
    if (retained.kind === "events" && repeat === 0) {
      const raw: unknown = JSON.parse(response.payload);
      assert(typeof raw === "object" && raw !== null && "records" in raw);
      assert.deepEqual(raw.records, facts.slice(sourcePosition.through), "replay changed a committed fact");
    }
  }
  assert(retained !== undefined);
  return { gap, savedGap: through - sourcePosition.through,
    mode, response: retained.kind, rowsOrEvents: retained.rows, bytes: retained.bytes,
    deviceRequestBytes: Buffer.byteLength(JSON.stringify(copy.position)),
    serverMedianMs: percentile(prepareTimes, 0.5), applyMedianMs: percentile(applyTimes, 0.5),
    totalMedianMs: percentile(totalTimes, 0.5), totalMaxMs: Math.max(...totalTimes),
    permissionOperations: retained.permissionOperations };
}

export function runBenchmark(outputDirectory: string, shape: Shape, batchSize: number,
  savePolicy: SavePolicy, logBodyReference: boolean): BenchmarkResult {
  const path = join(outputDirectory, shape === "provider" ? "provider-transcript.sqlite" : "router-transcript.sqlite");
  const operationPath = join(outputDirectory, "operations.sqlite");
  const writer = new SqliteRecord(path, shape, { logBodyReference });
  const reader = new SqliteRecord(path, shape, { readOnly: true, logBodyReference });
  writer.checkpoint();
  const expected = new Map<string, Item>();
  const held = new Map<number, DeviceCopy>();
  const { phases, stops } = committedJourney(savePolicy);
  const committedFacts = phases.flatMap(phase => phase.facts);
  const writes: WritePhaseResult[] = [];
  const progressPath = join(outputDirectory, "progress.jsonl");
  for (const phase of phases) {
    const phaseResult = savePhase(phase, writer, reader, batchSize, stops, held, expected, operationPath);
    writes.push(phaseResult);
    appendFileSync(progressPath, JSON.stringify(phaseResult) + "\n");
  }
  checkFinalView(expected);
  const expectedHash = viewHash(expected.values());
  const cut = writer.cut();
  const sqliteVersion = writer.db.prepare("SELECT sqlite_version() AS version").get()?.version;
  assert(typeof sqliteVersion === "string");
  assert.deepEqual(reader.search(searchTerm), [fixtureId(100)]);
  assert.equal(reader.cut().through, committedFacts.length);
  const disk = writer.checkpoint();
  writer.close();
  reader.close();

  const reopening = performance.now();
  const reopened = new SqliteRecord(path, shape, { readOnly: true, providerRun: fixtureId(100_004), logBodyReference });
  const current = new DeviceCopy();
  current.install(reopened.read(null));
  const reopenToViewMs = performance.now() - reopening;
  assert.equal(viewHash(current.items.values()), expectedHash);
  assert.equal(current.items.get(fixtureId(liveMessage))?.state, "open");
  assert.deepEqual(reopened.search(searchTerm), [fixtureId(100)]);
  checkOutcomes(operationPath);
  const returnRuns: ReturnResult[] = [];
  for (const [index, gap] of missedDistances.entries()) {
    const stop = stops[index];
    assert(stop !== undefined);
    const copy = held.get(stop);
    assert(copy !== undefined);
    returnRuns.push(measureReturn(copy, reopened, gap, "native", expectedHash, committedFacts));
    if (shape === "log" || shape === "tail") {
      returnRuns.push(measureReturn(copy, reopened, gap, "folded", expectedHash, committedFacts));
    }
  }
  if (shape === "log") {
    const oldestStop = stops.at(-1);
    assert(oldestStop !== undefined);
    const oldest = held.get(oldestStop);
    assert(oldest !== undefined);
    returnRuns.push(measureReturn(oldest, reopened, 50_000, "current", expectedHash, committedFacts));
  }
  reopened.close();
  const progress = writes.find(phase => phase.phase === "progress");
  const finish = writes.find(phase => phase.phase === "finish");
  assert(finish !== undefined);
  return {
    shape, savePolicy, logBodyReference, batchSize, factCount: cut.through, sqlite: sqliteVersion,
    checkpointDiskBytes: disk.allocatedBytes, checkpointLiveBytes: disk.liveBytes,
    routerTranscriptBytes: shape === "provider" ? 0 : disk.allocatedBytes,
    providerTranscriptBytes: shape === "provider" ? disk.allocatedBytes : 0,
    operationsBytes: statSync(operationPath).size,
    totalWalBytes: writes.reduce((sum, phase) => sum + phase.walBytes, 0),
    progressWalBytesPerFact: progress?.walBytesPerFact ?? null, finishWalBytesPerFact: finish.walBytesPerFact,
    readFloor: cut.floor, reopenToViewMs, cutHash: expectedHash, read: returnRuns, write: writes,
  };
}
