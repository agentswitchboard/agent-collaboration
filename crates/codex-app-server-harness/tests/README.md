# Codex app-server harness

The integration target exercises the public harness and protocol failures. Run under nextest for per-test process isolation. The installed-program case requires an isolated home and Unix socket support.

- `scripted` drives create, activation, duplicate hand-over, an unknown callback and the final reply through a duplex WebSocket.
- `wire_recovery` drives missing and busy threads, socket loss, overlapping history and live items, steer settlement and approval lifetimes. It distinguishes an unanswered request missing at two seconds from a retained decision, including a repeat buffered during a steer. `wire_fixture` supplies the scripted WebSocket, manual clock and custody observer.
- `wire_history` compares generated histories on the public binding to a model of the expected requests, answers and stops. It counts cuts with open and decided requests, a partial answer write, offline resolution and completion, stop during approval, multiple steers, changed server epochs and observed turns. Each case drives a delayed decided repeat, a blocked event consumer, a repeat before the observed lease and a page-capped reconnect.
- `wire_limits` covers HTTP MCP headers on open and repair, lifecycle boundaries, full notification buffers, stale replies, changed request content, and child death during backoff. It distinguishes approval capacity exhaustion at request 513 from a missing lease and checks that a late lease cannot admit the next turn's request.
- `wire_paging` checks newest-first recovery across separate row, byte and page limits, including the client ID after a lost start reply. If the running turn alone exceeds the item cap, it checks the replay omission count, chat notice, unknown delivery and Stop on the observed turn.
- `simulated` holds or partitions the app-server to client link during a catalogue RPC and during a running turn with an open approval.
- `installed` runs the installed 0.179.0 listener against a scripted loopback Responses endpoint. It is ignored unless selected explicitly.
- Unit cases in `src` exercise bounded item projection, permission and question translation, server request refusals and the three transition tables. The generated sequence exercises the shared ledger and reducers. It does not run a full app-server for each generated case.
