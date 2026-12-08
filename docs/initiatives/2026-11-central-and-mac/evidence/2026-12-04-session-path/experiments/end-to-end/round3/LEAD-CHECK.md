# Lead check: the joined run when the connection itself is lost (client Sol, round 12)

Checked 2026-12-05 04:09 by the M3/M4 Lead. Findings in FINDINGS.md; the forty-run matrix in matrix-final.json. Links point at the working folder `tmp/2026-12-04-experiments/sol-client/round12/`. My three reruns' screens are in `lead-rerun/`.

## What I did myself

1. **Reran three of the four ways of losing the connection** through the real pinned client on the phone link, loss seed 29, machine load 5 to 7. Each completed; each run's own check confirmed the exact transcript, the draft kept, and the prompt sent after recovery having one effect and being shown once. I read the labels off my own runs' screens.

| Mine | Labels, with time from the fault | Link usable again to a current view |
|---|---|---|
| The device's address gone at once | "CONNECTION LOST, reconnecting, read-only" at 0.1 s, then current | 827 ms |
| The machine restarted with a new record | "WAITING FOR SESSION, input held" 1.1 s; "NO RESPONSE, STALE VIEW, read-only" 5.1 s; "CHECKING REPLACEMENT" 5.5 s; "NEW RECORD, reloading, read-only" 9.5 s; then current | 3,492 ms |
| A 45 s cut (the connection times out at 30 s) | waiting 1.0 s; no response 5.1 s; checking replacement 5.4 s; those two alternating as attempts fail; "CONNECTION LOST, reconnecting" 31.0 s; "RECOVERING VIEW" 45.8 s; current at 46.1 s | 1,115 ms |

2. **Read the Sol's matrix file** (ten loss seeds by four ways): equal to its table.

| Way | Exact / draft kept / sent once, of 10 | Usable again to current: typical / slow one in ten / worst | Inside "same-connection return plus one handshake" |
|---|---|---|---|
| 45 s cut | 10 / 10 / 10 | 1,111 / 1,156 / 4,140 ms | 0 of 10 |
| Address gone at once | 10 / 10 / 10 | 835 / 3,554 / 6,108 ms | 2 of 10 |
| Machine restart, same record | 10 / 10 / 10 | 745 / 2,081 / 2,729 ms | 6 of 10 |
| Machine restart, new record | 10 / 10 / 10 | 1,273 / 2,975 / 5,566 ms | 0 of 10 |

## What I accept

- Losing the connection itself is survived through the real client: 40 of 40 journeys came back by themselves to the exact transcript, with the draft kept and the prompt typed during the outage sent once.
- It takes longer than the bet: about 0.7 to 1.3 s typically from the link being usable, with slow cases of 2 to 6 s. A new connection needs its handshake, then proof that the machine is the right one at the right record, then the missed stretch, and after a long cut that stretch is too big to ride in the proof.
- A machine that comes back with a new record at the same position number is recognised and the view is reloaded, not continued.
- In the silent cases the screen looked current for about the first second, before anything was known. That is the same "waiting after a second" as before.

## Not checked by me

- The same-record restart (not rerun); the late-old-reply control (a reply from the old connection moved the view back from 12 to 10 when the guard was off); the needless-dial controls; the source places.

## Limits

- One Mac, loopback, a test machine with made-up text. The address change is a change of port with the old one blocked and the old connection retired by the test.
- No Router, no real phone, no real change of network.
