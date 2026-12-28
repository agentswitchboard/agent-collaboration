# switchboard-session-read-service tests

Unit tests sit beside their code in `src/*_test.rs`: the revocation gate's fences, who may
read what, the pin table against a model, and the live-text batcher's join and coalescing.

## `integration` (`tests/integration/main.rs`)

The public read port (`SessionReadPort` on `ReadConnection`), driven directly over a real
`SessionLogWriter` and SQLite log, with the Host's session directory and approval disclosure
programmed by `support.rs`. No network and no daemon: HTTP serving and the live two-Mac
journey belong to other deliverables.

- `concurrent_reads` holds a commit across client reads and tests a workspace change at release.
- `follow_join` pauses between live subscription and the saved head. It checks saved positions,
  copied and buffered text, late publications, replacement, restart and the byte limit.
  The T-0138 Claude recording in `integration/claude_follow.json` keeps all 182 event positions,
  kinds and correlations. Surrogate IDs, item bodies and command text replace live content.
  The model checks newest pages, historical baselines, resumed and live frames, and frozen v1 bytes.
- `v22_page_limits`: Router-wide pin exhaustion and release, whole-item continuation in both
  directions, distinct queue versions on all 64 pins, and byte limits including waiting
  prompts on ordinary and around pages.
- `v22_capture`: changes between admission and capture, a waiting row out of order beside a
  held position, and the exact byte budget in both directions with 32 waiting prompts.
- `v22_damaged_queue`: a damaged waiting row is left out, across startup repair, and its
  session and every other still page, search and follow. Repairing the row brings its paused
  prompt back. Every kind of damage leaves the two prompts beside it on display.
- `v22_pinned_queue`: newest and around pins keep their own waiting prompts across queue
  changes. Expiry and restart end a pin. Revocation and feed loss cut both prepared and
  later replies, including waiting approvals. A different reader cannot reuse the pin.
- `v22_pages_against_live_writer`: a Hegel schedule of saves, corrections, live drafts, pins,
  rereads, follows, saves racing a join, fresh baselines, resumes from an applied position,
  draft-vs-final finishes, history replacements and restarts, checked against an independent
  model of every saved event; every follow is read past its target to a sentinel.
- `v22_cutoff_pins_and_restart`: slow-reader cutoff, the five-minute non-extending pin expiry
  and caps, restart with saved, in-memory and old-pin positions, history replacement, and
  `ItemTooLarge`.
- `v22_revocation`: the release barrier under each of the four advances (workspace epoch,
  allowance, person and organization revision), and an advance between a follow's admission
  and the start of its stream. It also checks that read-scope loss alone ends an idle follow
  without a store commit or ticket authority advance.
- `v22_feed_loss`: the barrier fails closed on the ticket authority feed (`sessions/DEL-23`):
  a lost feed ends a ticket follow at once and refuses new ticket requests, the local owner
  reads on, and a ticket still current reads again once the feed is ready. `support.rs`
  starts every rig with a ready feed, in the feed session fixture tickets are admitted under.
- `v22_guarded_hand_over`: the guarded port a network server hands replies over through
  (`mac-cutover/DEL-15`): pages, a multi-workspace search and follow frames prepared before an
  advance are refused at hand-over exactly where the advance cuts (A's workspace values spare
  B; ticket-wide values cut both), a refused frame becomes a refused end at its own ordinal,
  the hand-over runs while every advance must wait for the gate's lock, and refusals made
  before authorization are unfenced.
- `v22_ticket_binding`: a read under a ticket is bound to the ticket itself (`sessions/DEL-23`
  F2): at equal floors, removing its signing key, reaching its expiry on the injected clock,
  or replacing the ready feed session each cut a held page, a held follow frame and an idle
  follow, and a ticket current after the change reads on.
- `v23_live_text`: two readers rebuilding live text across a mid-item join (text added inside
  the join), the running tool output's newest 16 KiB window, and cadence under other items'
  saves.
- `v24_search_reader`: scope-filtered search, its cap, pages, expiry, scope binding, and
  reopening a hit.
- `v26_approval_reader`: approval waits as of a pin, redaction, and the authority's list kept
  apart.
- `v27_inspect_and_endings`: every call's endings, the identical refusal, and the reader's
  attempt wrapper.
- `v27_load_admission`: who may load a saved session (`mac-cutover/DEL-15`): the local owner
  alone loads only sessions bound to no workspace, a ticket only its workspaces, the owner with
  their ticket both; nonexistent and unauthorized loads are the same unfenced refusal; an
  authorized ending and an admitted load are fenced by the admitting authority.
