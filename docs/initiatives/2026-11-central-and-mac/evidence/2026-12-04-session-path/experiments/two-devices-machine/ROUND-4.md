# A fourth assignment: two devices on one session

First, the rule: **call no MCP tool** (a tool call that asks for approval ends your turn). The owner is asleep until 05:00 and asked for work to run through the night: decide reversible things yourself, record them, and do not end your turn at a milestone. Aim to have FINDINGS.md written by 04:15.

Round 3 is accepted. I reran the quinn urgent trials and recomputed your table from my own output: identical (once 155/895 acted, twice at 100 ms 155/280; the action ran exactly once in all 4,320 rows). Part A is on the report as "it lost: keep the session's stream and re-rank it", with your stream-allowance finding. Thank you for testing where each idea does nothing.

## Why this
The owner's need, in his words: "I want to be able to use the tool in the complex IDE on any device and talk to machines that are many-to-many with central." Everything tonight had one device per session. Nobody has tested a phone and a laptop on the same session at the same time. The decision record says only the Router writes a session, into a numbered log; each device reports what it has applied. Open with the owner: what a second device may do (watch, or also send, interrupt, answer).

## Your starting bet
**Two devices on one session can be made fully independent: each has its own connection, its own "in view" and its own admission on the machine, all reading one numbered log. The laptop on a good link never waits for the phone on a bad one, the machine's memory per slow device stays bounded, and an action from either lands exactly once and shows on both.** Make the best honest case, then try to break it.

## Do (your injected-clock harness, both libraries; quinn first if time is short)
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round4/).
2. One machine, one session producing live text and lasting events, 3 MB of history. Device L on the good link, device P on the phone link (and the deep-loss one). Each with its own interest, applied position and admission. Measure for L: live text typical and worst 1 in 100 with P absent, P present and healthy, P stalled for 10 s, P reading history, P reconnecting by a fresh connection. L must not change.
3. The slow reader: P falls behind. What does the machine hold for it, and how much? Compare (a) queue everything for P; (b) lasting events queue by position, live text is latest-only for P (the log is the queue, the machine holds a cursor, not bytes); (c) past a bound, P is told to take a fresh window. Memory on the machine over time, and what P sees when it catches up.
4. Actions from both: P sends an interrupt while L sends a prompt, within the same 50 ms, on different links, with a lost reply on one. Exactly one effect each, original outcome returned on retry (your action guard), and both devices see both outcomes in the same order from the log. Then the conflict the owner will have to rule on: both answer the same permission differently; L reverts while P's prompt is in flight. Show what the log's order makes of each, and what each device is told. Do not decide the policy; show the outcomes each policy gives.
5. Focus is per device: P views session A, L views session B on the same machine. The machine's admission must rank A's live text first for P and B's for L at the same time. Confirm one device's focus cannot demote the other's.
6. Three devices, and a device that vanishes without closing (its queue, its attachment, its interest): what the machine must expire and when.
7. Lateral: is there anything the two devices should tell each other directly, or through Central, that would make this better (for example "the other device is looking at this session now")? The owner has ruled that Central is not on the session's path; it is a separate connection for other messages.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round4/FINDINGS.md: verdict on the bet first, then what it changes in the design (what the machine holds per device, the bound, what an action needs), then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. A short message to the Lead when written.
