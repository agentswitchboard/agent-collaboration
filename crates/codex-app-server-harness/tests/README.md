# Codex app-server harness

The integration target exercises the public harness and protocol failures. Run under nextest for per-test process isolation. The installed-program case requires an isolated home and Unix socket support.

- `scripted` drives create, activation, duplicate hand-over, an unknown callback and the final reply through a duplex WebSocket.
- `wire_recovery` drives missing and busy threads, socket loss, overlapping history and live items, steer settlement and approval lifetimes. `wire_fixture` supplies the scripted WebSocket, manual clock and custody observer.
- `wire_history` compares generated histories on the public binding to a model of the expected requests, answers and stops. A connection cut replaces only the socket.
- `simulated` holds or partitions the app-server to client link during a real catalogue RPC.
- `installed` runs the installed 0.179.0 listener against a scripted loopback Responses endpoint. It is ignored unless selected explicitly.
- Unit cases in `src` exercise item projection, server request refusals and the three transition tables. The generated sequence exercises the shared ledger and reducers. It does not run a full app-server for each generated case.
