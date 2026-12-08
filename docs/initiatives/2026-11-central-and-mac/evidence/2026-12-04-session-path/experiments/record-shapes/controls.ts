import assert from "node:assert/strict";
import { appendFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fixtureId, recordId, replacementRecordId, sha256, viewHash } from "./journey-data.ts";
import type { Fact, Shape } from "./journey-data.ts";
import { DeviceCopy, inspectResponse, SqliteRecord } from "./sqlite-record.ts";
import type { EncodedResponse } from "./sqlite-record.ts";

function message(version: number, place: number, body: string): Fact {
  return { version, itemId: fixtureId(place), place, kind: "message",
    operation: "set", state: "finished", partCount: 1, body };
}

function pass(root: string, name: string, detail: object): void {
  const report = JSON.stringify({ name, ...detail });
  appendFileSync(join(root, "controls.jsonl"), report + "\n");
  console.log(report);
}

function encoded(data: object): EncodedResponse {
  const payload = JSON.stringify(data);
  return { payload, digest: sha256(payload) };
}

function openCopy(record: SqliteRecord): DeviceCopy {
  const copy = new DeviceCopy();
  copy.install(record.read(null));
  return copy;
}

function checkReplacement(root: string, shape: Shape): void {
  const old = new SqliteRecord(join(root, `${shape}-pre-replace.sqlite`), shape);
  const current = new SqliteRecord(join(root, `${shape}-replacement.sqlite`), shape, {
    storageIdentity: replacementRecordId, providerRun: replacementRecordId,
  });
  old.save([message(1, 1, "Before replacement")]);
  current.save([message(1, 1, "New record at the same number")]);
  const laptop = openCopy(current);
  const phone = openCopy(old);
  assert(phone.position !== null && laptop.position !== null);
  assert.throws(() => current.read({ ...current.cut(), through: 2 }), /position is ahead of the record/);
  assert.equal(phone.position.through, laptop.position.through);
  assert.notEqual(phone.position.record, laptop.position.record);
  const flawed = new DeviceCopy();
  flawed.position = phone.position;
  flawed.items = phone.items;
  // A service which treats an equal number as enough invents an empty success.
  flawed.install(encoded({ kind: "patch", position: phone.position, from: phone.position.through, records: [] }));
  assert.notEqual(viewHash(flawed.items.values()), viewHash(laptop.items.values()));
  assert.equal(phone.install(current.read(phone.position)), "snapshot");
  assert.equal(viewHash(phone.items.values()), viewHash(laptop.items.values()));
  const late = openCopy(old);
  const delayedDemand = late.beginDemand();
  const delayedSnapshot = old.read(null);
  const newDemand = late.beginDemand();
  late.install(current.read(late.position), newDemand);
  assert.throws(() => late.install(delayedSnapshot, delayedDemand), /retired view demand/);
  assert.equal(viewHash(late.items.values()), viewHash(laptop.items.values()));

  let sameIdentityRestoreMissed = false;
  if (shape !== "provider") {
    const wrongRestore = new SqliteRecord(join(root, `${shape}-same-id-restore.sqlite`), shape, { storageIdentity: recordId });
    wrongRestore.save([message(1, 1, "New branch, but restore kept the old record ID")]);
    const misled = openCopy(old);
    assert.equal(misled.position?.record, wrongRestore.cut().record);
    misled.install(wrongRestore.read(misled.position));
    assert.equal(misled.position?.through, wrongRestore.cut().through);
    assert.notEqual(viewHash(misled.items.values()), viewHash(openCopy(wrongRestore).items.values()));
    wrongRestore.close();
    sameIdentityRestoreMissed = true;
  }
  old.close();
  current.close();
  pass(root, "equal-number-replacement", { shape, bothClaimsEqualAtVersion: 1, ignoredIdentityDiverged: true,
    checkedIdentityForcedSnapshot: true, sameIdentityRestoreMissed, retiredSnapshotRejected: true,
    aheadOfRecordRefused: true });
}

function checkConsistencyScope(root: string): void {
  const path = join(root, "cut-scan.sqlite");
  const writer = new SqliteRecord(path, "rows");
  writer.save([message(1, 1, "A old"), message(2, 2, "B old")]);
  const reader = new SqliteRecord(path, "rows", { readOnly: true });
  const correct = openCopy(reader);
  const stitched = openCopy(reader);
  writer.save([message(3, 1, "A at the cut"), message(4, 2, "B at the cut")]);
  const cut = writer.cut();
  const prior = correct.position;
  assert(prior !== null && cut.through === 4);
  const wholeRead = reader.read(prior, "native", () => {
    writer.save([message(5, 2, "B after the cut")]);
  });
  correct.install(wholeRead);
  assert.equal(correct.position?.through, 4);
  assert.equal(correct.items.get(fixtureId(2))?.body, "B at the cut");

  // Same upper cut and same WHERE clause but separate SQLite snapshots. B moved beyond the old cut.
  const foundLater = writer.db.prepare(`
    SELECT itemId, place, kind, state, body, partCount, version FROM saved_item
    WHERE version > 2 AND version <= 4 ORDER BY version
  `).all();
  assert.equal(foundLater.length, 1);
  const stale = encoded({ kind: "patch", position: cut, from: 2, records: foundLater });
  stitched.install(stale);
  assert.equal(stitched.position?.through, 4);
  assert.equal(stitched.items.get(fixtureId(2))?.body, "B old");
  assert.notEqual(viewHash(stitched.items.values()), viewHash(correct.items.values()));

  // A damaged final chunk must leave the previously installed cut and rows in place.
  assert.throws(() => correct.install({ ...wholeRead, payload: wholeRead.payload.slice(0, -5) }), /incomplete response/);
  assert.equal(correct.position?.through, 4);
  correct.install(reader.read(correct.position));
  assert.equal(correct.items.get(fixtureId(2))?.body, "B after the cut");
  assert.equal(correct.position?.through, 5);
  reader.close();
  writer.close();
  const coverageWriter = new SqliteRecord(join(root, "incomplete-coverage.sqlite"), "rows");
  coverageWriter.save([message(1, 1, "Newest range"), message(2, 2, "Unchanged older range")]);
  const incomplete = openCopy(coverageWriter);
  incomplete.items.delete(fixtureId(2));
  coverageWriter.save([message(3, 1, "More recent text in the held range")]);
  incomplete.install(coverageWriter.read(incomplete.position));
  assert.equal(incomplete.position?.through, 3);
  assert.notEqual(viewHash(incomplete.items.values()), viewHash(openCopy(coverageWriter).items.values()));
  coverageWriter.close();
  pass(root, "mixed-cut-and-coverage", { atCut: 4, checked: "B at the cut", mixed: "B old",
    retainedWhenResponseIncomplete: 4, nextCutRepaired: 5, incompleteBaseCannotCertifyWholeView: true });
}

function checkTombstoneRetention(root: string): void {
  const writer = new SqliteRecord(join(root, "tombstones.sqlite"), "rows");
  writer.save([message(1, 1, "This row will be removed"), message(2, 2, "This row survives")]);
  const copy = openCopy(writer);
  const safe = openCopy(writer);
  const bad = openCopy(writer);
  writer.save([{ ...message(3, 1, ""), operation: "remove", state: "removed", partCount: 0 }]);
  copy.install(writer.read(copy.position));
  assert(!copy.items.has(fixtureId(1)));
  writer.db.prepare("DELETE FROM saved_item WHERE state='removed'").run();
  bad.install(writer.read(bad.position));
  assert.equal(bad.position?.through, 3);
  assert(bad.items.has(fixtureId(1)), "dropping the removal without a reset should make a stale ghost");
  writer.db.exec("UPDATE cut SET floor=through");
  assert.equal(safe.install(writer.read(safe.position)), "snapshot");
  assert.equal(viewHash(safe.items.values()), viewHash(copy.items.values()));
  writer.close();
  pass(root, "retire-tombstone", { retainedMarkRemovedItem: true, unannouncedPruneLeftGhost: true,
    floorForcedSnapshot: true });
}

function checkSupersededFact(root: string, shape: Shape): void {
  const left = new SqliteRecord(join(root, `${shape}-ask-A.sqlite`), shape);
  const right = new SqliteRecord(join(root, `${shape}-ask-B.sqlite`), shape);
  const initial = message(1, 1, "The two hypothetical sessions begin alike.");
  left.save([initial]);
  right.save([initial]);
  const sourcePosition = left.cut();
  const ask: Fact = { ...message(2, 2, "Permission to read generated logs"),
    operation: "ask", kind: "permission", state: "asked" };
  const answer: Fact = { ...message(3, 2, "Permission answered"),
    operation: "answer", kind: "permission", state: "answered" };
  left.save([ask, answer]);
  right.save([{ ...ask, body: "Permission to read generated fixtures" }, answer]);
  assert.equal(left.read(null).payload, right.read(null).payload, "closed views should be identical");
  const shortCanDistinguish = left.read(sourcePosition).payload !== right.read(sourcePosition).payload;
  assert.equal(shortCanDistinguish, shape === "log" || shape === "tail");
  for (let version = 4; version <= 560; version += 20) {
    const facts = Array.from({ length: Math.min(20, 561 - version) },
      (_, index) => message(version + index, 4, "Shared subsequent value"));
    left.save(facts);
    right.save(facts);
  }
  assert.equal(viewHash(openCopy(left).items.values()), viewHash(openCopy(right).items.values()));
  const longCanDistinguish = left.read(sourcePosition).payload !== right.read(sourcePosition).payload;
  assert.equal(longCanDistinguish, shape === "log");
  const expired = inspectResponse(left.read(sourcePosition)).kind;
  left.close();
  right.close();
  pass(root, "same-final-view-different-permission-ask", { shape, shortCanDistinguish,
    longCanDistinguish, replyAfterTailExpired: expired });
}

function checkShownFirst(root: string): void {
  const writer = new SqliteRecord(join(root, "shown-before-save.sqlite"), "rows");
  writer.save([message(1, 1, "Previously confirmed")]);
  const early = openCopy(writer);
  const later = openCopy(writer);
  const position = writer.cut();
  const phantom = { itemId: fixtureId(1), place: 1, kind: "message", state: "finished",
    body: "Show first phantom", partCount: 1, version: 2 };
  // Deliberately move the device’s position for bytes the writer never committed.
  early.install(encoded({ kind: "patch", from: 1, position: { ...position, through: 2 }, records: [phantom] }));
  writer.save([message(2, 1, "Different fact with reused version")]);
  later.install(writer.read(later.position));
  early.install(writer.read(early.position));
  assert.equal(early.position?.through, later.position?.through);
  assert.notEqual(viewHash(early.items.values()), viewHash(later.items.values()));
  early.install(writer.read(early.position, "current"));
  assert.equal(viewHash(early.items.values()), viewHash(later.items.values()));
  writer.close();
  pass(root, "shown-first-plus-version-reuse", { position: 2, falselyEqualBeforeRepair: true, knownGoodReset: true });
}

function checkWeakerProvider(root: string): void {
  const providerPath = join(root, "limited-provider.sqlite");
  const provider = new SqliteRecord(providerPath, "provider");
  provider.save([message(1, 1, "Transcript body survives")]);
  const reader = new SqliteRecord(providerPath, "provider", { readOnly: true });
  assert.equal(openCopy(reader).items.get(fixtureId(2))?.state, undefined);
  assert.throws(() => new SqliteRecord(join(root, "unavailable-provider.sqlite"), "provider", { readOnly: true }));
  reader.close();
  provider.close();
  pass(root, "weaker-provider", { permissionMissingFromTranscript: true,
    unavailableProviderCannotServeColdView: true, fixtureProviderContainsActionOutcomes: false });
}

function checkDevicePersistence(root: string): void {
  const path = join(root, "device-copy.sqlite");
  const device = new DatabaseSync(path);
  device.exec(`
    PRAGMA journal_mode=WAL;
    PRAGMA synchronous=FULL;
    CREATE TABLE held_copy (
      id TEXT PRIMARY KEY, record TEXT NOT NULL, through INTEGER NOT NULL, body TEXT NOT NULL,
      created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
    );
  `);
  device.prepare("INSERT INTO held_copy VALUES (?, ?, 1, 'Old row', 1, 1)").run(fixtureId(999), recordId);
  const observer = new DatabaseSync(path, { readOnly: true });
  const getCopy = (): object | undefined => observer.prepare("SELECT through, body FROM held_copy").get();
  const initial = getCopy();
  device.exec("BEGIN IMMEDIATE; UPDATE held_copy SET through=2, body='New row', updated_at=2");
  assert.deepEqual(getCopy(), initial);
  device.exec("ROLLBACK");
  assert.deepEqual(getCopy(), initial);
  device.exec("UPDATE held_copy SET through=2, updated_at=2");
  const broken = observer.prepare("SELECT through, body FROM held_copy").get();
  assert.equal(broken?.through, 2);
  assert.equal(broken?.body, "Old row");
  device.exec("BEGIN IMMEDIATE; UPDATE held_copy SET through=1, body='Old row', updated_at=1; COMMIT");
  assert.deepEqual(getCopy(), initial);
  device.exec("BEGIN IMMEDIATE; UPDATE held_copy SET through=2, body='New row', updated_at=2; COMMIT");
  assert.equal(observer.prepare("SELECT body FROM held_copy").get()?.body, "New row");
  observer.close();
  device.close();
  const reopened = new DatabaseSync(path, { readOnly: true });
  assert.equal(reopened.prepare("SELECT through FROM held_copy").get()?.through, 2);
  assert.equal(reopened.prepare("SELECT body FROM held_copy").get()?.body, "New row");
  reopened.close();
  pass(root, "device-copy-atomic-cut", { whileStaged: "old row at 1", afterRollback: "old row at 1",
    brokenCursorOnly: "old row at 2", reopenedAfterRepair: "new row at 2" });
}

function checkSingleHotItem(root: string, shape: Shape): void {
  const path = join(root, `${shape}-single-hot-item.sqlite`);
  const store = new SqliteRecord(path, shape);
  const initial: Fact = { ...message(1, 1, "T".repeat(65_536)), kind: "tool", state: "open" };
  store.save([initial]);
  const held = openCopy(store);
  store.save([{ ...initial, version: 2, body: "!", operation: "append" }]);
  const response = store.read(held.position);
  held.install(response);
  assert.equal(held.items.get(initial.itemId)?.body, initial.body + "!");
  const measured = inspectResponse(response);
  store.close();
  pass(root, "single-small-append-to-hot-item", { shape, deltaBytes: 1, priorBodyBytes: 65_536, ...measured });
}

export function runControls(outputDirectory: string, selected: readonly Shape[]): void {
  const controls = join(outputDirectory, "cases");
  mkdirSync(controls);
  for (const shape of selected) {
    checkReplacement(controls, shape);
    checkSupersededFact(controls, shape);
    checkSingleHotItem(controls, shape);
  }
  checkConsistencyScope(controls);
  checkTombstoneRetention(controls);
  checkShownFirst(controls);
  checkWeakerProvider(controls);
  checkDevicePersistence(controls);
}
