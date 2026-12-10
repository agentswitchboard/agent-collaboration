# switchboard-session-command-service tests

- `integration/`: the command owner's public port (`SessionCommandPort` and the owner's
  turn-ended, dispatch and title-publish entry points) driven over a real session log writer on
  a SQLite file, a made-up agent and a stand-in for Central's list. One module per rule group
  (`r60`…`r79`), the V30 Hegel race campaign with its recorded reachability, and V31 (status
  questions across restarts never reach the agent).
- `e2e/`: V29 and V39. The `session-command-child` binary runs the real owner on the real log
  file and aborts the process at a named `CommandStep`; the test reopens the same file in
  process, asks what happened, resends, and counts the effects the child forced to disk. Also
  V36's software half (the log forces every commit).
- `support/`: the rig, the made-up agent and Central's stand-in, shared by both aggregates.
  Time is one injected `ManualClock`; no test reads or sleeps on the wall clock.
