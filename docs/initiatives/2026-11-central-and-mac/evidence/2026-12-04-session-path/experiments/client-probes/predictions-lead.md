# Lead's predictions for the real-client probes (written 4 Dec 2026, 18:25 ET, before the helper started)

From reading `client/src/solid/data.ts`, `connection.ts`, `tui/src/routes/session/index.tsx`. Each is a guess to be checked, not a finding.

- P1 page and event crossing.
  - a. Event applied first, page already contains its effect, page arrives: correct (the page replaces the list).
  - b. Page was cut before event E; E is applied before the page response lands: E's effect is lost when the page replaces the list. A lost text delta heals at the part's end event. A lost "message added" leaves the row missing, and later deltas for it are dropped (`editAssistant` returns when the row is not loaded).
  - c. Page contains E's effect and E is delivered after: a delta is appended twice (doubled text until the end event); a repeated start adds a second part that stays on screen.
  - The client's 10 ms queue means case b can happen even if the shim never emits during a page request.
- P2 repeats and misorder: repeated delta doubles characters until the end event; repeated start leaves an extra part for good; repeated end is harmless unless a later part has started, in which case it overwrites that later part; a late delta for an earlier part lands on the latest part; a tool event that arrives after its result moves the tool's shown state backwards.
- P3 prompt reply held: the second prompt's request is not sent until the first settles; both rows are drawn at once; there is no timeout; a failed first reply releases the second.
- P4 interrupt: the request on the wire names the session and an optional `resume` flag only. Nothing identifies the turn.
- P5 two clocks: with far-side ids minted by a clock behind the client's, a revert cuts the wrong rows in at least one direction of skew.
- P6 error names: our shim's current names do not trigger the client's recovery branches (for example dropping a missing session); the person sees a generic failure or nothing.
- P7 focus on a warm switch: the client sends no transcript request; a plugin sees the route change within about one frame (under 50 ms); so a plugin is the only early signal and it is fast enough.
