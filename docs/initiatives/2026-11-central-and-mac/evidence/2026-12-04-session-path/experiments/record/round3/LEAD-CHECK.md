# Lead check: record Sol round 3 (did my action run?)

Written 2026-12-05 00:30 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); drivers and raw output stay in `tmp/2026-12-04-experiments/record/` (`d32/`, `out/d32/`).

## What I reran myself

`node d32/test-action-custody.ts <my folder>` (Node 26.11.1, load about 22, 23 s, exit 0): the whole suite, with real SIGKILL of the test Router and a separate fake provider process.

- 96 correctness cells. 92 are identical to the Sol's in every field. The other 4 differ only in one elapsed-time field (`unknownForMs`, about 280 ms in mine against 307 to 314 in the Sol's).
- From my own rows, for each of the four action kinds (send a prompt, interrupt, answer a permission, remote revert), with the provider's acknowledgement lost and the Router killed:
  - ask for status with the same id: stays "unknown", 1 effect;
  - send again blindly: **2 effects**;
  - send again with a key the provider remembers (provider also killed and restarted): 1 effect;
  - the same, after the provider forgot the key: **2 effects**;
  - ask the provider and get "yes, I have it": settled, 1 effect.
- With the first call still in flight: believing the provider's "not seen" and resending made 2 provider attempts; keeping "unknown" made 1; a provider-side refusal of the old call ended with it refused.

## Not rerun or not checked

- The 256 timing samples ran in my run too but I did not compare them; the widths of the uncertain window quoted in the findings are the Sol's and come from a fake provider with chosen delays.
- The reading of public provider documentation (which providers remember a key, and for how long). I did not open those pages.
- I did not open D32 on the specification again for this check; the Sol quotes it.

## What it means

- There are three honest answers and the test shows where each applies: not sent (safe to send once more with the same id), done (the saved answer is read back), and may have happened.
- "May have happened" cannot be turned into yes or no by the Router alone, by waiting, or by the link coming back. Only the provider can settle it.
- Sending again is only safe before the Router has marked the action as dispatching, or when the provider guarantees it still remembers the key.
- A test fixture and a fake provider. Nothing here says how often a person would see "may have happened".
