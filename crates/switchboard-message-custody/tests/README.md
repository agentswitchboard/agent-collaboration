# Message custody tests

Sibling `*_test.rs` modules exercise the pure flush and custody policies, including generated event orders checked against independent models.

`integration` exercises message custody through its public API, including committed inbox decisions, receipt settlement, reopening the owning SQLite file, real OS `SIGKILL` pre-/post-claim board-notice crash recovery (`board_notice_sigkill`), O2 stalled-writer and same-mark healthy-only baseline isolation (`board_notice_fairness`), and a store-fault campaign that compares the caller's write view with a scripted Central peer.

`direct_message_v4_cases` checks one notice for five readable messages, a deferred
session and reoffers across reconnects and restarts. `direct_message_sigkill`
kills the writer before and after the durable claim, reads SQLite before recovery
and checks whether the restarted worker offers the message again.

`receipt_work` counts SQLite instructions at fixed open work and checks startup
recovery. `receipt_history` compares frames and stored outcomes with a full-read
model on two copies of the file. Both use invented rows from `receipt_fixtures`.
