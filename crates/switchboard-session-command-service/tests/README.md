# switchboard-session-command-service tests

- `integration/`: the command owner's public port (`SessionCommandPort` and the owner's
  turn-ended, dispatch and title-publish entry points) driven over a real session log writer on
  a SQLite file, a made-up agent and a stand-in for Central's list. One module per rule group
  (`r60`…`r79`), the V30 Hegel race campaign (checked against the test's own reference model of
  the waiting list, the agent's deliveries and the withdrawn senders, with each race counted
  only after its outcome is asserted), and V31 (status questions across restarts never reach
  the agent; an unknown request asked while recording is behind is not retired).
- `e2e/`: V29, V31 and V39. The `session-command-child` binary runs the real owner on the real
  log file and aborts the process at a named `CommandStep` or one of its own cuts (before a
  submit, after the restart repair, before a queue change, after status questions, after an
  unforced save); right before the abort it forces a marker naming that cut. `child_runs`
  fails unless the child died of SIGABRT with exactly the requested marker. The test reopens
  the same file in process, asks what happened, resends, and counts the effects the child
  forced to disk. Also V36's software half: the killed child's own writer connection settings,
  and a save never forced before the kill is absent while the forced one stands.
- `support/`: the rig, the made-up agent and Central's stand-in, shared by both aggregates.
  Time is one injected `ManualClock`; no test reads or sleeps on the wall clock.
