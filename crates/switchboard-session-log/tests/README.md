# Session log tests

Colocated unit tests (`src/*_test.rs`) cover the schema and its forced-write
settings, the refusal of a stored event or history id that is not a UUIDv7
and of a stored boolean other than 0 or 1, the event codec, the search index's
chosen words, the draft journal's refusals and compaction (with a property
test against an independent fold), the R32/R46 cut of a draft over the item
limit (its first 256 KiB and last 64 KiB of encoded text, its full size and
where its kept start ends saved with the cut, with property tests of the cut
and of Appends onto a cut, whose start never moves; the Verifier's
mixed-width Append case is checked as saved and as recovered after a
restart), the refusal of a stored id with version 7 but not the RFC 4122
variant, one forced group's atomicity,
restart repair (which recovers a cut draft as cut, with its full size),
the pieces a restart cannot read (each broken link, and drawn mixes of whole and
damaged sessions with a reach count for each kind), the notice a page shows in
an unreadable item's place,
the approval view merger, and the title reads: one session's title and the
titles owed to Central cost the same SQLite steps beside 100 or 5,000 others,
the owed ones are read through their partial index, and a damaged title row,
or a stored title Central could never take, is refused.

The capture tests compare the whole live queue with the receipt fold after
each save, hand-back, restart and history replacement. A damaged row is left
out and named; changes to an item's place are rejected. The pinned read and follow cost tests count SQLite
VM steps at 100 and 5,000 rows. Follow replay is measured separately from
the baseline.

`schema_upgrade_test.rs` fills three sessions using the five migrations shipped
in 0.1.256. It checks that those migrations remain the start of the chain,
then compares the saved histories, views, older page, queues, receipts,
draft, title and approval waits after upgrading and reopening, then checks that
the upgraded log accepts and returns another item and queued prompt. One
history reproduces an item moved by an older writer and checks both event versions
and a subsequent correction at the stored place.

The draft cut's marker and full size were added by their own migration
(`20261208000000_session_log_draft_cut.sql`), so the kept version 1 log file
below still opens with its recorded migration checksum.

## `integration` (`tests/integration/main.rs`)

The store's public API on real SQLite files. Shared builders live in
`tests/support/session_log_fixtures.rs`.

- `upgrade_0_1_256` checks released receipts and queue history through upgrade,
  reopening and archive. It includes a hand-back, an authority pause and a
  damaged waiting row between two readable prompts.
- `v24_search_index`: V24's index half. The chosen kinds are found with their
  speaker and nothing else is; a finished tool, a correction and a replaced
  history change what is found; a correction is found at exactly its
  correcting event; a reader on its own connection sees only committed words
  while a save is held open at its commit; concurrent saves across sessions;
  a remote reader finds only its workspaces.
- `v28_event_formats`: V28's saved-log half. A kept version 1 log
  (`tests/fixtures/v1-plain-json-session-log.json`, its stored columns) reads
  back as written; a newer encoding reads only where the Router knows it; an
  unknown version is refused; empty and nonempty request ids survive reopen.
  A kept version 1 log file (`tests/fixtures/v1-plain-json-session-log.sqlite`)
  opens and reads back as written, and fails the build that strips the request
  id and the build that renames `turnId`. That file was saved once by the
  version 1 store (DEL-13): the row export's six events through
  `commit_group`, the wait's close naming its open's turn and item, the last
  event carrying the synthetic request id `req-synthetic-0193`, then
  checkpointed so the file alone holds them. Tests open a copy, never the kept
  file, and it is never rewritten.
- `v29_waiting_bytes_and_kept_bodies`: the bytes every session's waiting
  entries hold, queued or paused, count a body kept by reference whole and
  never a deleted entry; a waiting row whose queued event is not a queued
  prompt is refused, not counted; the restart sweep keeps a pulled-back
  prompt's body readable and releases a cancelled one's.
- `stored_values_of_another_type`: every column of every table of a filled log
  takes bytes, text and a negative number in turn. Every read answers or blames
  one row, the next saves do too, another session keeps saving, and the log
  still starts.

## `e2e` (`tests/e2e/main.rs`)

Whole-process journeys: the signed `session-log-writer-child` binary runs a
named workload and stops itself outright at a named fault point of a named
step; the test reopens the file and compares it with an independent record.
A process kill proves atomicity, not physical power loss (V35, held).

- `v21_crash_atomicity`: every cut of every save leaves the whole save or none
  of it; a repair cut part way is finished once by the next start; three
  wrong builds fail the record: the one that confirms before its forced save,
  the one that splits one save into several transactions, and the one that
  writes its repair twice.
- `v34_interval_saves`: a reply saved at every interval and cut mid-stream is
  recovered with exactly its last saved text and when it was taken; no draft
  save uses an event number; the end-only and naive-append builds fail.
- `v37_draft_journal`: `Replace`-only, `Replace`-then-`Append`, and appends
  past an 8-byte bound (`v37-byte-bound`) hold exactly the record, the
  journal's own rows included, at every cut, before and after a repair that is
  itself cut; the save that passes the byte bound retires every older row in
  that same save; a draft word is searchable only once the reply finishes with
  it; the build that saves a `Replace` as an `Append` fails.
