# What is validated, and what is not

The current statement of the design is the plan page (see where-things-are.md). This file is the short ledger of match and gap.

**Does the data match that direction? (checked 09:12 ET 5 Dec against the investigation report)**

| Part of his direction | Data under it | Matches |
| --- | --- | --- |
| Our heuristics decide what is handed over; the library orders it | His shape had the best live text (0.21 / 0.61 s), report `#first-note` | Yes, but on quinn |
| quiche re-ranks at once when focus changes | Probe: none of the old stream went out first, report `#library-first` | Yes |
| BBR v2 | Most even of four controllers, report `#congestion-matrix`, `#outage-controllers` | Yes, but without our heuristics or priorities in the test |
| tokio-quiche carrying it | One helper's six-session trial, never checked by a Lead | Barely |
| **All of it together** | **Run 09:37 ET 5 Dec on raw quiche, injected clock, 20 seeds, rerun and recomputed by the Lead** (`tmp/2026-12-04-experiments/sol-holdback/round9/LEAD-CHECK.md`). Against the quinn single-writer reference on the phone link: live text for the session in view better (212 / 738 ms against 317 / 798), **first fresh text after a focus switch slower in 20 of 20 seeds (864 against 260 ms)**, caught up about the same (1.9 against 1.6 s), all history slower (55 against 24 s). Each part is needed: unchanged priorities, no admission, Cubic, or pacing asked the wrong way each made it worse | **Partly: better live text, slower first text after a switch** |
| tokio-quiche on a Mac | Its stock wrapper does not take the pace-before-building path on macOS (pacing offload is off for the client and enabled for Linux sockets only; source opened by the Lead). 9 of 12 real-socket runs completed; none was timing-grade on this loaded Mac | **Open: either drive quiche ourselves on Apple platforms or change the wrapper** |

Closest runs, neither of them it: one timed quiche run with budget and credit (Cubic, one seed, `#library-first`); the composed journey with quiche and BBR v2 (6 of 6, raw quiche, `#composition`). Nothing on a real phone. A validation test of the exact combination was sent at 09:12 (see "Helpers").

## Tested on 5 Dec and rerun by the Lead (detail in helpers.md and the research record page)

- Ids computed from the record hold for settled rows; a queued prompt needs a sender-only hand-off and a Router receipt per request; an id must be tied to its record.
- With interval saves on, the log is 3 to 43% bigger than rows, by body size; X changes journal writes, not file size.
- After a restart, devices agree only if each drops to the saved text.
- A lasting save waits behind a tick that has started (171 to 175 ms behind a held one); skipping ticks when busy can leave nothing saved.
- Live pieces carrying the whole text so far: exact in 9 of 9 faults in the real client; neither form can reach an earlier text part.

## Never run anywhere

The owner's exact link arrangement as one test (sent 5 Dec, see helpers.md); the real Router; a real phone; Central; the same steps beside Rex or local Claude Code; real session sizes; real agents other than one Claude run under a kill.

## Already tested: a fresh connection when a phone changes network (corrected 09:49 ET 5 Dec; the Lead had listed it as untested and the owner caught it)

Report `#leaves-out`, table "t-race" (both libraries simulated on an injected clock; the previous Lead reran the deciding cells): after the phone's address changed, the old connection was useful again "never, in 30 s" in either library as it is; one fresh connection had the view useful in 100 ms with a new handshake and 50 ms resumed. Three guards were each needed (the attachment number, the action's original id, the applied place), and the machine must allow two attachments per device for a moment. In the composed journey quiche finished a page in flight on a replacement connection (0.9 s for the connection and 2.7 s for the page in one rerun, after the test's 18 s deadline). Not tested: the same through tokio-quiche on real sockets; how fast a real phone tells the app its route changed.

## Pacing in tokio-quiche, by platform (corrected 09:50 ET 5 Dec after the owner named the platforms)

From the pinned source, opened by the Lead: the worker waits for the library's release time only when pacing offload is on (`worker.rs:775-781`); the connecting side is configured with it off (`raw.rs:113`); the socket capability that turns it on is built for Linux only (`capabilities.rs:385`). So, as shipped: a daemon on a **Linux VM** (the accepting side, which sends most of the data) can pace through the operating system; a daemon on a **Mac** cannot; a gateway on a **Mac or iPhone** (the connecting side) does not pace on any platform. None of this was measured; whether a Linux VM's network setup honours the feature is not checked. No test has built or run anything on an iPhone.
