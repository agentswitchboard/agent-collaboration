# How to work with the owner on this, and how Leads have failed him

**How to work with the owner on this.** This is complicated work. He asks a question to check whether the data and the Lead's understanding match what he asked for. Answer that question first, directly, yes or no, from data you have opened, and say exactly which part has no data. Do not answer from memory or a summary, do not re-argue a direction he has stated, and do not start reorganising or building while he is waiting for the answer. His words, 5 Dec: "If you aren't validating you're going to make mistakes and do a bad job and infuriate me."

## How Leads have failed him here, repeatedly

1. Answered from a summary or the decision file instead of the pages and his words.
2. Narrowed a concept he named into something measurable, or into an A/B/C list.
3. Catalogued existing code or today's Router and called it design.
4. Wrote text and tables where a system picture was needed.
5. Asked him to confirm what he had already said.
6. Declared success without doing the core of the job.
7. (New Lead, first hour, 5 Dec) Took the milestone map as the frame: asked him whether an invented M3 was "done", which parts go in which milestone, and which device comes first. He had asked what we need to succeed together, as on 4 Dec. M3 is not designed; there is nothing to gate.

## Said by the Lead on 5 Dec and then corrected by tests

**Things the Lead told him today that tests then corrected** (do not repeat the first version): the log "costs about what rows cost" (it is 3 to 43% more, by body size); live text "needs only an offset" (it needs part, record and a rising version, and three checks at the shim); "skip a tick when the writer is busy" (it can starve the saves); "save the device's prompt id on the item" (a queued prompt has no item yet; a receipt per request); "the library is not locked" (he has stated it).

## More corrections from reading the report

- A live piece needs more than an offset: it names its session, turn, part and record and carries a version that only goes up (report `#choice-live`).
- There are three places, not one: in the numbered log, in the text of the item being written, and in each page being fetched (report `#composition`, the collisions table).
- An action's own record is separate from the session log (report `#action-fate`).

- 5 Dec, what the Lead told the owner about tokio-quiche that the partner then corrected (he asked for the check): "a pacing change is tens of lines" (too broad: 25 to 60 narrow, 80 to 180 defensible; the existing wait is not pacing); "nobody upstream has asked for it" (a related draft, PR 2771, is open); "our own driver is roughly the wrapper's 2,200 routing lines" (wrong: five packages of work, uncosted); "every connecting gateway has pacing hard-coded off" (only the raw entry point); "9 of 12 through the wrapper" (3 of 6); "half the history delivered" (catch-up delivered, no history piece complete). Lesson kept: a line count is not a cost, and a search that finds nothing is not "nobody".

- 5 Dec 13:16: "You let the cache expire. Set 55 min crons till 9pm." Eight one-shot ticks set for 14:11, 15:06, 16:01, 16:56, 17:51, 18:46, 19:41, 20:36 (session-only: set them again after any restart of this session). Each tick checks the Router Host and sends round 11 if it can.

- 5 Dec 13:41: "I literally keep asking you not to make slop; validate stuff with Sol before you come to me." And: "What are we trying to do? What's the goal, what should you be coming to me with?" Before it: "Why is your diagram so simple? It has no idea of how the client interacts with the system and what the topology is and what our session structure is"; "I asked you: if there are distributed writers asking to make changes, to send prompts to a shared store, why wouldn't ordering and idempotency matter? Isn't that what the family of ideas of Lamport clocks is?"; "why is this stuff in TUI [terminal drawings] in the above message?" What the Lead had done wrong in that hour: shown him a decision brief, system pictures and an ordering answer minutes after writing them, none seen by the partner; drawn the system as three abstract boxes; drawn in the terminal against his rule that architecture goes on an HTML page.
