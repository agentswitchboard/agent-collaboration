import assert from "node:assert/strict";
import { DatabaseSync, type StatementSync } from "node:sqlite";
import { existsSync, statSync } from "node:fs";
import { Buffer } from "node:buffer";
import { fixtureId, foldFact, recordId, sessionId, sha256, visibleItems } from "./journey-data.ts";
import type { Fact, Item, ItemKind, ItemState, Operation, Shape } from "./journey-data.ts";

export interface Position {
  readonly session: string;
  readonly record: string;
  readonly through: number;
}

export type ReadStrategy = "native" | "current" | "folded";
type ResponseKind = "events" | "patch" | "snapshot";

interface EnvelopeBase {
  readonly position: Position;
  readonly from: number | null;
}
type Envelope =
  | EnvelopeBase & { readonly kind: "events"; readonly records: readonly Fact[] }
  | EnvelopeBase & { readonly kind: "patch" | "snapshot"; readonly records: readonly Item[] };

export interface EncodedResponse {
  readonly payload: string;
  readonly digest: string;
}

interface OpenOptions {
  readonly storageIdentity?: string;
  readonly providerRun?: string;
  readonly readOnly?: boolean;
  readonly logBodyReference?: boolean;
}

const maximumTail = 512;
const retainAfterCheckpoint = 256;

const itemKinds: readonly ItemKind[] = ["message", "tool", "permission", "summary"];
const states: readonly ItemState[] = ["open", "finished", "asked", "answered", "removed", "interrupted"];
const operations: readonly Operation[] = ["set", "append", "finish", "remove", "ask", "answer", "interrupt"];

function stringField(row: Record<string, unknown>, key: string): string {
  const value = row[key];
  assert(typeof value === "string", `Expected string ${key}`);
  return value;
}

function integerField(row: Record<string, unknown>, key: string): number {
  const value = row[key];
  assert(typeof value === "number" && Number.isSafeInteger(value), `Expected integer ${key}`);
  return value;
}

function enumField<TValue extends string>(values: readonly TValue[], row: Record<string, unknown>, key: string): TValue {
  const raw = stringField(row, key);
  const value = values.find(candidate => candidate === raw);
  assert(value !== undefined, `Unexpected ${key} ${raw}`);
  return value;
}

function objectField(value: unknown): Record<string, unknown> {
  assert(typeof value === "object" && value !== null && !Array.isArray(value));
  return { ...value };
}

function decodeItem(value: unknown): Item {
  const row = objectField(value);
  return {
    itemId: stringField(row, "itemId"),
    place: integerField(row, "place"),
    kind: enumField(itemKinds, row, "kind"),
    state: enumField(states, row, "state"),
    body: stringField(row, "body"),
    partCount: integerField(row, "partCount"),
    version: integerField(row, "version"),
  };
}

function decodeFact(text: string): Fact {
  const raw: unknown = JSON.parse(text);
  return decodeFactObject(raw);
}

function decodeFactObject(raw: unknown): Fact {
  const row = objectField(raw);
  return { ...decodeItem(row), operation: enumField(operations, row, "operation") };
}

function encodeEnvelope(envelope: Envelope): EncodedResponse {
  const payload = JSON.stringify(envelope);
  return { payload, digest: sha256(payload) };
}

function decodeEnvelope(response: EncodedResponse): Envelope {
  assert.equal(sha256(response.payload), response.digest, "incomplete response");
  const raw: unknown = JSON.parse(response.payload);
  const reply = objectField(raw);
  const header = objectField(reply.position);
  const position = {
    session: stringField(header, "session"),
    record: stringField(header, "record"),
    through: integerField(header, "through"),
  };
  const from = reply.from === null ? null : integerField(reply, "from");
  const kind = stringField(reply, "kind");
  assert(Array.isArray(reply.records));
  const entries: readonly unknown[] = reply.records;
  if (kind === "events") return { position, from, kind, records: entries.map(decodeFactObject) };
  assert(kind === "snapshot" || kind === "patch");
  return { position, from, kind, records: entries.map(decodeItem) };
}

export class DeviceCopy {
  position: Position | null = null;
  items = new Map<string, Item>();
  private currentDemand = 0;

  beginDemand(): number {
    this.currentDemand += 1;
    return this.currentDemand;
  }

  install(response: EncodedResponse, requestDemand = this.currentDemand): ResponseKind {
    assert.equal(requestDemand, this.currentDemand, "retired view demand");
    const envelope = decodeEnvelope(response);
    const prior = this.position;
    const next = envelope.position;
    assert.equal(next.session, sessionId, "wrong session");
    if (envelope.kind !== "snapshot") {
      assert(prior !== null && prior.record === next.record && prior.through === envelope.from, "unverified base");
      assert(next.through >= prior.through, "older response");
    } else if (prior !== null && prior.record === next.record) {
      assert(next.through >= prior.through, "snapshot moved backwards without a new record");
    }
    // Do not mutate the visible state or the position until the entire cut has checked out.
    const staged = envelope.kind === "snapshot" ? new Map<string, Item>() : new Map(this.items);
    if (envelope.kind === "events") {
      assert(envelope.from !== null);
      let expected = envelope.from + 1;
      for (const fact of envelope.records) {
        assert.equal(fact.version, expected, "missing saved event");
        foldFact(staged, fact);
        expected += 1;
      }
      assert.equal(expected - 1, next.through, "advertised end does not match replay");
    } else {
      const seen = new Set<string>();
      for (const item of envelope.records) {
        assert(!seen.has(item.itemId), "duplicate item in cut");
        seen.add(item.itemId);
        assert(item.version <= next.through, "row newer than its cut");
        if (envelope.kind === "patch") {
          assert(envelope.from !== null && item.version > envelope.from, "patch does not follow base");
        }
        if (item.state === "removed") staged.delete(item.itemId);
        else staged.set(item.itemId, item);
      }
    }
    this.items = staged;
    this.position = next;
    return envelope.kind;
  }
}

export class SqliteRecord {
  readonly shape: Shape;
  readonly path: string;
  readonly db: DatabaseSync;
  readonly providerRun: string;
  readonly logBodyReference: boolean;
  private readonly statements = new Map<string, StatementSync>();

  constructor(path: string, shape: Shape, options: OpenOptions = {}) {
    this.path = path;
    this.shape = shape;
    this.providerRun = options.providerRun ?? fixtureId(100_003);
    this.logBodyReference = options.logBodyReference ?? false;
    assert(!this.logBodyReference || shape === "log");
    this.db = new DatabaseSync(path, { readOnly: options.readOnly ?? false });
    this.db.exec("PRAGMA busy_timeout=10000");
    if (options.readOnly) return;
    // Appended WAL bytes can be measured exactly as a file-length difference between truncate checkpoints.
    this.db.exec("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA fullfsync=OFF; PRAGMA wal_autocheckpoint=0");
    this.db.exec(`
      CREATE TABLE IF NOT EXISTS cut (
        id TEXT PRIMARY KEY, session_id TEXT NOT NULL UNIQUE, through INTEGER NOT NULL,
        floor INTEGER NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
      );
      CREATE TABLE IF NOT EXISTS saved_item (
        itemId TEXT PRIMARY KEY, place INTEGER NOT NULL, kind TEXT NOT NULL, state TEXT NOT NULL,
        body TEXT NOT NULL, partCount INTEGER NOT NULL, version INTEGER NOT NULL,
        created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
      );
      CREATE VIRTUAL TABLE IF NOT EXISTS search_item USING fts5(item_id UNINDEXED, body);
    `);
    this.statement("INSERT OR IGNORE INTO cut VALUES (?, ?, 0, 0, 0, 0)").run(options.storageIdentity ?? recordId, sessionId);
    if (shape === "rows") this.db.exec("CREATE INDEX IF NOT EXISTS item_by_change ON saved_item(version)");
    if (shape === "log" || shape === "tail") {
      this.db.exec(`
        CREATE TABLE IF NOT EXISTS event (
          id TEXT PRIMARY KEY, version INTEGER NOT NULL UNIQUE, wire TEXT NOT NULL,
          created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
        );
      `);
    }
    if (this.logBodyReference) {
      this.db.exec("CREATE INDEX IF NOT EXISTS event_for_item ON event(json_extract(wire, '$.itemId'), version)");
    }
  }

  statement(sql: string): StatementSync {
    const prepared = this.statements.get(sql);
    if (prepared !== undefined) return prepared;
    const statement = this.db.prepare(sql);
    this.statements.set(sql, statement);
    return statement;
  }

  close(): void {
    this.db.close();
  }

  cut(): Position & { floor: number } {
    const row = this.statement("SELECT id, through, floor FROM cut WHERE session_id = ?").get(sessionId);
    assert(row !== undefined);
    return {
      session: sessionId,
      record: this.shape === "provider" ? this.providerRun : stringField(row, "id"),
      through: integerField(row, "through"),
      floor: integerField(row, "floor"),
    };
  }

  private eventRange(after: number, through: number): Fact[] {
    return this.statement("SELECT wire FROM event WHERE version > ? AND version <= ? ORDER BY version")
      .all(after, through).map(row => decodeFact(stringField(row, "wire")));
  }

  private saveItem(fact: Fact): void {
    if (fact.operation === "append" || fact.operation === "interrupt") {
      const appendBody = fact.operation === "append" && !this.logBodyReference ? fact.body : "";
      const update = this.statement(`
        UPDATE saved_item SET body=body || ?, state=?, version=?, updated_at=?
        WHERE itemId=? AND state='open'
      `).run(appendBody, fact.state, fact.version, fact.version, fact.itemId);
      assert.equal(update.changes, 1, "append without an open item");
      return;
    }
    const storedBody = this.logBodyReference ? String(fact.version) : fact.body;
    this.statement(`
      INSERT INTO saved_item VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(itemId) DO UPDATE SET place=excluded.place, kind=excluded.kind,
        state=excluded.state, body=excluded.body, partCount=excluded.partCount,
        version=excluded.version, updated_at=excluded.updated_at
    `).run(fact.itemId, fact.place, fact.kind, fact.state, storedBody,
      fact.partCount, fact.version, fact.version, fact.version);
  }

  private updateSearch(fact: Fact): void {
    // Only finished text, never a provisional tool fragment, is in this test's search policy.
    if (fact.operation === "append" || fact.operation === "interrupt") return;
    // Fixed UUID suffixes are unique fixture slots. FTS5 supplies its own integer row key.
    const searchRow = Number.parseInt(fact.itemId.slice(-12), 16);
    this.statement("DELETE FROM search_item WHERE rowid = ?").run(searchRow);
    if (fact.state === "finished") {
      this.statement("INSERT INTO search_item(rowid, item_id, body) VALUES (?, ?, ?)")
        .run(searchRow, fact.itemId, fact.body);
    }
  }

  beginWrite(): void {
    this.db.exec("BEGIN IMMEDIATE");
  }

  writeInside(facts: readonly Fact[]): void {
    const prior = this.cut();
    let version = prior.through;
    for (const fact of facts) {
      version += 1;
      assert.equal(fact.version, version, "writer must supply every next committed position");
      if (this.shape === "log" || this.shape === "tail") {
        this.statement("INSERT INTO event VALUES (?, ?, ?, ?, ?)").run(
          fixtureId(300_000 + version), version, JSON.stringify(fact), version, version);
      }
      if (this.shape !== "tail") this.saveItem(fact);
      this.updateSearch(fact);
    }
    let floor = prior.floor;
    if (this.shape === "tail" && version - floor > maximumTail) {
      const checkpoint = version - retainAfterCheckpoint;
      for (const fact of this.eventRange(floor, checkpoint)) this.saveItem(fact);
      this.statement("DELETE FROM event WHERE version <= ?").run(checkpoint);
      floor = checkpoint;
    }
    this.statement("UPDATE cut SET through = ?, floor = ?, updated_at = ? WHERE session_id = ?")
      .run(version, floor, version, sessionId);
  }

  commit(): void {
    this.db.exec("COMMIT");
  }

  save(facts: readonly Fact[]): void {
    this.beginWrite();
    try {
      this.writeInside(facts);
      this.commit();
    } catch (error) {
      this.db.exec("ROLLBACK");
      throw error;
    }
  }

  private resolveBody(item: Item): Item {
    if (!this.logBodyReference) return item;
    const base = Number(item.body);
    assert(Number.isSafeInteger(base));
    const source = this.statement("SELECT wire FROM event WHERE version = ?").get(base);
    assert(source !== undefined);
    const baseFact = decodeFact(stringField(source, "wire"));
    assert.equal(baseFact.itemId, item.itemId, "body pointer refers to another item");
    if (base === item.version) return { ...item, body: baseFact.body };
    const appended = this.statement(`
      SELECT json_extract(wire, '$.body') AS part FROM event
      WHERE json_extract(wire, '$.itemId') = ? AND version > ? AND version <= ?
        AND json_extract(wire, '$.operation') = 'append'
      ORDER BY version
    `).all(item.itemId, base, item.version).map(row => stringField(row, "part"));
    return { ...item, body: baseFact.body + appended.join("") };
  }

  private selectSaved(): Map<string, Item> {
    const rows = this.statement("SELECT itemId, place, kind, state, body, partCount, version FROM saved_item")
      .all().map(decodeItem).map(item => this.resolveBody(item));
    return new Map(rows.map(item => [item.itemId, item]));
  }

  private projectRows(cut: Position & { floor: number }): Map<string, Item> {
    const current = this.selectSaved();
    if (this.shape === "tail") {
      for (const event of this.eventRange(cut.floor, cut.through)) foldFact(current, event);
    }
    return current;
  }

  // The callback permits a deterministic writer commit after this reader establishes its SQLite snapshot.
  read(position: Position | null, strategy: ReadStrategy = "native", afterCut?: () => void): EncodedResponse {
    this.db.exec("BEGIN");
    try {
      const cut = this.cut();
      afterCut?.();
      const exactScope = position?.session === cut.session && position.record === cut.record;
      if (exactScope) assert(position.through <= cut.through, "position is ahead of the record");
      const canResume = exactScope && position.through >= cut.floor && position.through <= cut.through;
      const current = { session: cut.session, record: cut.record, through: cut.through };
      let envelope: Envelope;
      if (this.shape === "tail" && strategy === "folded" && exactScope &&
          position.through >= 0 && position.through <= cut.through) {
        // Replay has a shorter lifetime than these retained row versions and deletion marks.
        const patches = [...this.projectRows(cut).values()].filter(item => item.version > position.through)
          .sort((left, right) => left.version - right.version);
        envelope = { position: current, from: position.through, kind: "patch", records: patches };
      } else if (!canResume || strategy === "current" || this.shape === "provider") {
        envelope = { position: current, from: null, kind: "snapshot", records: visibleItems(this.projectRows(cut).values()) };
      } else if (this.shape === "rows" || (this.shape === "log" && strategy === "folded")) {
        const patches = this.statement(`
          SELECT itemId, place, kind, state, body, partCount, version FROM saved_item
          WHERE version > ? AND version <= ? ORDER BY version
        `).all(position.through, cut.through).map(decodeItem).map(item => this.resolveBody(item));
        envelope = { position: current, from: position.through, kind: "patch", records: patches };
      } else {
        envelope = { position: current, from: position.through, kind: "events",
          records: this.eventRange(position.through, cut.through) };
      }
      this.db.exec("COMMIT");
      return encodeEnvelope(envelope);
    } catch (error) {
      this.db.exec("ROLLBACK");
      throw error;
    }
  }

  search(token: string): string[] {
    return this.statement("SELECT item_id FROM search_item WHERE search_item MATCH ? ORDER BY item_id")
      .all(token).map(row => stringField(row, "item_id"));
  }

  walBytes(): number {
    const walPath = `${this.path}-wal`;
    return existsSync(walPath) ? statSync(walPath).size : 0;
  }

  checkpoint(): { allocatedBytes: number; liveBytes: number } {
    const checkpoint = this.db.prepare("PRAGMA wal_checkpoint(TRUNCATE)").get();
    assert(checkpoint !== undefined && checkpoint.busy === 0, "checkpoint was busy");
    const pageSize = this.db.prepare("PRAGMA page_size").get()?.page_size;
    const free = this.db.prepare("PRAGMA freelist_count").get()?.freelist_count;
    assert(typeof pageSize === "number" && typeof free === "number");
    const allocatedBytes = statSync(this.path).size;
    return { allocatedBytes, liveBytes: allocatedBytes - pageSize * free };
  }
}

export function inspectResponse(response: EncodedResponse): { kind: string; bytes: number; rows: number; permissionOperations: string[] } {
  const envelope = decodeEnvelope(response);
  const permissionOperations = envelope.kind === "events"
    ? envelope.records.filter(fact => fact.kind === "permission").map(fact => fact.operation)
    : envelope.records.filter(item => item.kind === "permission").map(item => item.state);
  // Count the 32 binary digest bytes in addition to the UTF-8 message.
  return { kind: envelope.kind, bytes: Buffer.byteLength(response.payload) + 32,
    rows: envelope.records.length, permissionOperations };
}
