# Message custody tests

Sibling `*_test.rs` modules exercise the pure flush and custody policies, including generated event orders checked against independent models.

`integration` exercises message custody through its public API, including committed inbox decisions, receipt settlement, reopening the owning SQLite file, real OS `SIGKILL` pre-/post-claim board-notice crash recovery (`board_notice_sigkill`), O2 stalled-writer and same-mark healthy-only baseline isolation (`board_notice_fairness`), and a store-fault campaign that compares the caller's write view with a scripted Central peer.

`direct_message_v4_cases` checks one notice for five readable messages, a deferred
session and reoffers across reconnects and restarts. `direct_message_sigkill`
kills the writer before and after the durable claim, reads SQLite before recovery
and checks whether the restarted worker offers the message again.

`direct_message_load` keeps a week-long message for seventy sessions that never answer and
checks that a healthy session is still told within the same minute mark.

`inbox_read_is_seen` walks every handover state a message can be in when its own session reads
it: an unsettled one becomes Seen and owes its receipt, a settled one or one whose notice is
being written stays, and another session's or an abandoned read changes nothing.
`inbox_readability_histories` generates arrivals, notice marks, cutoffs, restarts and
retention over SQLite: an accepted message is in its session's inbox for 60 days unless
its notice was refused.

`inbox_custody::closed_session_inbox` checks that closing a recipient stops pending
automatic notices without deleting the message. It reopens SQLite, checks a refused
new arrival and its generation-bound receipt, and accepts a fresh message after reopen.

`hung_inventory_handover` checks that when one session inventory hangs during a mark,
lookup uses at most half of each visit's remaining budget so direct messages and board
notices for known sessions of other programs still arrive in that mark, while readable
lists deliver immediately at the mark.
