# switchboard-session-command-service tests

- `integration/`: the command owner's public port (`SessionCommandPort` and the owner's
  turn-ended, dispatch and title-publish entry points) driven over a real session log writer on
  a SQLite file, a made-up agent and a stand-in for Central's list. One module per rule group
  (`r60`…`r79`), including generated queue histories with the production ticket feed receiver,
  authority changes around a claim and automatic recovery on reconnect,
  the V30 Hegel race campaign (checked against the test's own reference model of
  the waiting list, the agent's deliveries and the withdrawn senders, with each race counted
  only after its outcome is asserted), and V31 (status questions across restarts never reach
  the agent; an unknown request asked while recording is behind is not retired).
  `fork_reasons` checks the saved reason and replay for a fork refused before
  dispatch or by the agent. It also checks that a permanent writer refusal gets
  one readback and a stopped writer schedules no retry.
  `waiting_reasons` checks the queue, follow and status responses by version and permission.
  Both campaigns draw holds during histories with other waiting prompts.
  They check retained text, uncertain receipts, authorized removal and idle progress
  after subsequent actions. Only generated histories count toward reach.
  `queue_interleavings` covers edits during outages, placement backpressure,
  restart, uncertain removal, truthful wait reasons and the overflow boundary.
  `queue_text_retry` checks session isolation, retry deadlines, removal and
  shutdown when the writer cannot read a queued prompt's text.
  The queue durability cases cover hand-back, damaged entries, recovery after
  recording stalls, and the effects of close, archive, compaction and fork.
  `saved_lifecycle` checks close, explicit reopen and archive across the two
  read versions. Generated histories track every accepted prompt and repeat
  each fork against the same request id, including across state changes.
- `e2e/`: V29, V31 and V39. The `session-command-child` binary runs the real owner on the real
  log file and aborts the process at a named `CommandStep`, one of its own cuts (before a
  submit, after the restart repair, before a queue change, after status questions, with a save
  handed to the writer and never run, after a confirmed save), or a cut inside one of the log's
  saves, `<save>:<fault point>`, through the log's fault probe (inside the receipt and claim
  save, the placement save, a pull-back's save and the restart's queue pause); right before the
  abort it forces a marker naming that cut. `child_runs` fails unless the child died of SIGABRT
  with exactly the requested marker. The test reopens the same file in process, asks what
  happened, resends, and counts the effects the child forced to disk. Also V36's software
  half: the settings of the writer connection that committed a confirmed save, read on it
  right after the commit, and the check over them that fails on a control child whose writer
  stopped forcing (`--unforced-control`) though its commit completed and reopens fine.
- `support/`: the rig, the made-up agent and Central's stand-in, shared by both aggregates.
  Time is one injected `ManualClock`; no test reads or sleeps on the wall clock.
