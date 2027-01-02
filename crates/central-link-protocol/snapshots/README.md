# Mac Wire Vocabulary Snapshots

Each `mac-vocabulary-<N>.json` file records the canonical JSON Schema of every
`ToRouter` production frame Central can send to a Mac at `MacVocabulary(N)`:

- `mac-vocabulary-0.json`: what `v0.1.256` Macs read. Generated once from tag
  `v0.1.256` using the same `MacToRouterFrame` projection (`ToRouter`
  `DataFrame` variants, `RegisterRun` + `MacWorkReply` answers, production
  `MacCall` requests without `test-support` calls).
- `mac-vocabulary-1.json`: what `v0.1.257+` Macs read (adds closed-session
  words and `closeSession` / `reopenSession` / `listClosedMachineSessions`
  replies). `v0.1.257` itself does not send the header yet, so Central treats
  it as `0`; the first release that sends `1` is the one after it.
- `mac-vocabulary-3.json`: what Macs read once sessions on other Macs can be
  started, prompted and controlled (adds those calls and their answers).
- `mac-vocabulary-4.json`: what Macs read once a direct message waits seven
  days (adds the `stillWaiting` outcome). The longer `timeLeft` is a reader
  limit the schema cannot show; older Macs get at most 900,000 ms.
- `mac-vocabulary-6.json` is the frozen v0.1.286 Push-on-Change schema (#778).
  It adds `MachineChangeNotice` and the Welcome frame’s `centralVocabulary`.
- `mac-vocabulary-7.json` adds approval lease activation, expiry, and decision attribution.
- `mac-vocabulary-8.json` adds W2 Rust parity (D230). It covers the
  ten-minute notice cadence, Central busy reason, board status and project order,
  wake recovery, schedule instructions and timing, fresh-session runs and summaries,
  and ephemeral session promotion.

## When `mac_vocabulary_snapshot_matches_current_code` fails

If a change adds a new word, enum variant, or field to a frame Central can send
to a Mac:

1. Increment `MacVocabulary::CURRENT` in `crates/central-link-protocol/src/mac_vocabulary.rs`.
2. Add the downgrade rule(s) in `mac_vocabulary_downgrade.rs` so every older vocabulary
   number receives only words and fields its stored snapshot accepts.
3. Generate and commit `snapshots/mac-vocabulary-<CURRENT>.json` (using
   `BLESS_MAC_VOCABULARY_SCHEMA=1`).
4. Extend the downgrade reachability checks in both the sample definitions
   (`mac_vocabulary_downgrade_samples_test.rs`) and the test that counts and
   verifies them (`mac_vocabulary_downgrade_test.rs`) so every newly added word
   is exercised in every wire location where it can stand.

**Never overwrite a released snapshot.** Once a vocabulary number corresponds to
a shipped release, its `mac-vocabulary-<N>.json` file is frozen and must never
be written again. In particular, **`mac-vocabulary-1.json` is frozen as well:**
`v0.1.257`, a shipped release, reads exactly this schema even though no release
has sent the number `1` yet. The next new word — including any new word inside
an answer to `closeSession`, `reopenSession`, or `listClosedMachineSessions` —
must be number `2`. `BLESS_MAC_VOCABULARY_SCHEMA=1` is only for writing the
snapshot of a new, unreleased vocabulary number.

**Never replace the answer to a call that is newer than the reader's number.**
An answer goes only to the Mac that made the call, so only words inside it get
an older form — never swap the call reply itself for a refusal. In particular,
`v0.1.257` sends no header and counts as `0` although it reads and asks for
`closeSession`, `reopenSession`, and `listClosedMachineSessions`.

## What JSON Schema cannot see (manual check required)

JSON Schema checks enum variants, struct fields, tag names, and
`additionalProperties: false`, but **cannot** detect a custom `Deserialize` or
`TryFrom` reader constraint that got wider on Central (for example: a longer
title limit, a larger attempt count, a relaxed string format, or a changed
cross-field rule in `ScheduleOperationError`, `WakeOperationError`,
`ScheduleRunSummaryView`, `ApprovalWindow`, or `TimeLeft`).

Whenever you change a custom `Deserialize` or `TryFrom` implementation for any
type reachable from a `ToRouter` frame, check by hand whether an older Mac's
reader accepts every value Central can now emit. If not, bump
`MacVocabulary::CURRENT` and downgrade the value for older Macs.
