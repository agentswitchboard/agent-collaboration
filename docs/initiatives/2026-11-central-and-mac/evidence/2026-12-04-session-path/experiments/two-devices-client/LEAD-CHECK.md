# Lead's check of "two devices on one session, as the unchanged client sees them", 4 Dec 2026 23:05 ET

Opened by me in the vendored client (521ceac): a committed revert drops pending items with id below the boundary and cuts the transcript at the first row whose id is at or above it, comparing ids as text (client/src/solid/data.ts:1265-1281); ids are made from each process's own clock and a counter (schema/src/identifier.ts:16-31).

Rerun by me with the Sol's driver (bun drive.ts <cell> <skew>): two real client processes each time, this Mac at load about 47. Each outcome equals the Sol's:

| Case | Mine |
|---|---|
| basic, clocks equal | the other device's prompts appear once each; the local draft survives; a scrolled view keeps every row where it was |
| clock, 2 s apart, both send within 1 ms | each screen shows its own prompt first while pending; both converge to the same order; a revert that should keep the first prompt removes both on both screens |
| canonical-ack, 2 s apart (the shim gives the client ids in the log's order) | same order on both screens while pending; the revert keeps the right row on both |
| interrupt-arm | A armed Escape on turn ONE; B stopped ONE; TWO started; A's second Escape sent an interrupt whose target was TWO |
| interrupt-guard (our plugin owns the gesture) | the old arm was refused; a fresh double Escape stopped TWO |
| permission-enter-after | B answered; A's Enter then sent A's draft as a prompt |
| permission-guard | that Enter was refused once; nothing sent |

Not rerun by me: the other 25 cells (queue against steer, forms, both-interrupt race, pending prompts behind a revert, the notice).
What I accept: watching and drafting on a second device works with the unchanged client as it is; sending from both, answering, interrupting and reverting each have a concrete wrong outcome unless the shim assigns ids from the log's order and our plugin guards the gesture.
