# switchboard-session-read-service tests

Unit tests sit beside their code in `src/*_test.rs`: the revocation gate's fences, who may
read what, the pin table against a model, and the live-text batcher's join and coalescing.

## `integration` (`tests/integration/main.rs`)

The public read port (`SessionReadPort` on `ReadConnection`), driven directly over a real
`SessionLogWriter` and SQLite log, with the Host's session directory and approval disclosure
programmed by `support.rs`. No network and no daemon: HTTP serving and the live two-Mac
journey belong to other deliverables.

- `v22_pages_against_live_writer`: a Hegel schedule of saves, corrections, live drafts, pins,
  rereads, follows and saves racing a join, checked against an independent model of every
  saved event.
- `v22_cutoff_pins_and_restart`: slow-reader cutoff, fixed pin expiry and caps, restart with
  saved and in-memory positions, history replacement, and `ItemTooLarge`.
- `v22_revocation`: the release barrier under workspace and ticket-wide revocation.
- `v23_live_text`: two readers rebuilding live text across a mid-item join, and the running
  tool output cap.
- `v24_search_reader`: scope-filtered search, its cap, pages, expiry, scope binding, and
  reopening a hit.
- `v26_approval_reader`: approval waits as of a pin, redaction, and the authority's list kept
  apart.
- `v27_inspect_and_endings`: every call's endings, the identical refusal, and the reader's
  attempt wrapper.
