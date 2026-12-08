# Lead's check of the client probes (19:06 ET, 4 December 2026)

- Reran P1, P2 and P5 myself with `bun --conditions=browser`. Every verdict and final state matched the helper's saved output: P1 25 of 25 lines, P2 10 of 10, P5 9 of 9.
- My first rerun of P1 omitted that flag and crashed on the last case after 21 matching lines. The helper found the cause (solid-js loads its server build without the flag, and the store then applies no reducers) and made its library refuse to run that way. The 21 matching lines of that first run prove nothing.
- Read `out/tui/runs/p4-183942/interrupts.json`: two requests, same method, path, query, empty body. Read the P7 trace: ten goal requests, no session or page reads on a switch.
- Read `open-code-shim.ts:146-148`: our shim already special-cases the goal request, so it reaches the shim under the app's own launch.
- Not checked by me: P3 and P6 outputs line by line, the L2 screen captures, the timings.

## My predictions (predictions-lead.md) against the results
- Held: P1 a, b and c for deltas and starts; the 10 ms queue makes the crossing possible with a silent feed; P2 in every case I listed; P3 (second prompt held, no timeout, a failed first reply releases it); P4; P5 (wrong rows in at least one direction: it was both); P6 in outline.
- Failed: I predicted no request at all on a switch between held sessions, so a plugin would be the only early signal. The client's built-in goal feature sends one, naming the session, about 16 ms after the key.
- Not predicted by me: in order b a lost "new assistant" row silently drops every later event for that row; "tool success" before "tool called" is dropped.

## Added 19:07 ET
The helper noted that "the goal request reaches our shim under the app's own launch" was still an inference from the shim having a handler. Checked: the 3 December trace of our own app's launch records it (`evidence/2026-12-03-opencode-surface-map/tui-run/trace.jsonl` line 25, `POST /api/rpc/opencode.goal/get`), and four screen-experiment traces of that day contain it too. So the request does reach the shim today with the app's own settings. Not shown by that trace: that it fires on every switch between held sessions under the app's settings; that part is from the probe's launch, which added one plugin and turned tabs on.
