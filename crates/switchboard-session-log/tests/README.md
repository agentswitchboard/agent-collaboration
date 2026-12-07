# Session log tests

Colocated unit tests (`src/*_test.rs`) cover the schema and its forced-write
settings, the event codec, the search index's chosen words, the draft
journal's refusals and compaction (with a property test against an
independent fold), one forced group's atomicity, restart repair, and the
approval view merger.

## `integration` (`tests/integration/main.rs`)

The store's public API on real SQLite files. Shared builders live in
`tests/support/session_log_fixtures.rs`.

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
- `v37_draft_journal`: `Replace`-only and `Replace`-then-`Append` journals
  hold exactly the record at every cut, before and after a repair that is
  itself cut; a draft word is searchable only once the reply finishes with
  it; the build that saves a `Replace` as an `Append` fails.
