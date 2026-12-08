# Step B · the model, before any page (working notes)

Kept by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), started 27 November 2026, 02:52 EST. **Working notes, not a design and not for the owner.** They exist so the next sitting starts from the model and not from an options list. Sources: `../evidence/2026-11-26-step-b-evidence.md` (a helper's source reading), `../evidence/2026-11-26-step-b-page-review.md` (the review that failed the first page, all twelve findings accepted), and what I read myself at main `30b864735`: `provider_item_projection.rs:355–417`, `session_event.rs:118–232`, the hub's `publish` and `snapshot`, `harness_lifecycle.rs:23–33`, `session_item.rs` of the payloads crate.

## Five things with five different names

The first page blurred these. Each gets one sentence and one owner.

| Thing | What it is | Who makes it | Today |
| --- | --- | --- | --- |
| **Reported content** | What a harness says an item is at one moment: a user's message, an assistant's message, thinking, tool call or plan, or a session notice. It has no place | The harness, from the agent's report, after merging the agent's partial updates | `SessionItem { item_id, kind, text }`: structure dropped |
| **Peer key** | The agent's own handle for the thing it is reporting (a tool call id, a message id), with the kind of thing it names. It is what a later update, a completion or an approval points at | The agent; the harness passes it on | The tool call id is used as the item id directly; a message id likewise; one map for both |
| **Item id** | The one id a client sees for an item across the session (my decision D16: the agent's where unique and stable, else the Router's) | Memory, when it first places the item | Whatever the projection chose; can collide across kinds |
| **Display place** | Where the item is drawn: its turn, its assistant group and the group's order, its own order, and when it was first seen. Never changes | Memory, when it first places the item | Not held; a snapshot sorts by the latest event's number, so an updated item moves |
| **Issued position** | Where a reader has got to: the history's number and the number of the last version it was sent. Grows with every version | Memory, each time it issues a version | `sequence` and `replay_epoch`; this part is right and must not be reused as the place |

The typed item a client reads (`Item` in the payloads crate) is reported content plus item id plus display place. The read slice adds the issued position around it.

## What compiles today, checked

`ItemBody::Assistant { group: GroupPlace, body: AssistantBody }`: the group is on the wrapper, not inside `AssistantBody`. So `UserBody`, `AssistantBody` and `SessionBody` are already placement-free, and a harness can build them. What does not exist is a type that says "one of those three, with no place": the wrapper `ItemBody` is the only thing that carries the role, and it needs the group. A small role-only enum over the three bodies is the missing type under the shared-body way. (This is the review's finding 1, read against `session_item.rs`.)

## Two lives, each to be a declared machine (initiative D61)

**An item in memory**, per peer key, inside one history:

- absent → placed (first admitted report: a start, or an update with no start when the stream guard admits it) → updated any number of times → final (completion);
- place and group are fixed at "placed" and no later event changes them;
- to settle, each with a named outcome and no silent repair: a second start for a placed key; an update with no start; a completion with no body ever seen; a report arriving after final; a peer key reused in a later turn; a tool key equal to a message key.

**A session's view in memory:**

- unavailable (nothing kept) → available for history *n* → replaced by history *n+1*;
- the events that move it, read by the reviewer in the hub's inbox: a rebase that keeps the rows; a displaced controller or lost history that clears them; a load, which runs a fresh replay (new Router-made ids, a replay boundary first); a resume, which marks history unavailable and replays nothing; and, once step C exists, adoption of a kept view that is whole (the owner's D18);
- step B promises a fixed place **inside one history** and nothing across a replacement. A reader's old position never continues into a new history; it is told to start again (mac-side D37).

Both get Hegel property tests where the machine lives. Check V13 grows the case the review named: A starts, B starts, A updates; a reader that had got as far as B then resumes and must receive A's new version, while a fresh snapshot still draws A before B.

## Seams, each with one contract

1. **Agent → harness.** The agent's own protocol. Normalizing it, merging partial updates (absent keeps, present replaces; null and empty told apart), bounding text, and choosing "other" with the raw input when a tool is not recognised all happen inside the harness. This is where rule R28 lives. Nothing ACP-shaped crosses.
2. **Harness → controller.** The harness contract's event, whose type the controller's side chooses (`HarnessLifecyclePayloads::Event`; initiative D59 is the record of that arrangement and I have not read it yet: **read it before anything else**). One fact per admitted report: the peer key, the kind, the reported content whole (not a patch), final or not.
3. **Controller → memory.** The owner's publication, which knows the turn. Memory places.
4. **Memory → the ways out.** The read slice gets the placed item with its issued position. Each old way out gets what it shows today, derived at its own edge; which of them still exist after harness D7 and mac-foundation D16 is to be marked per surface before any cost is counted.

## The question that may still be the owner's

Whether reported content is **one vocabulary** shared by the harness fact and the client's item (the tool call, its action, its state: defined once), or two with a checked mapping. The review's narrower form of the first is worth weighing before anything is drawn: share only the placement-free tool call value first, inside the existing event, and leave messages as they are.

Before it can be put to him, each form needs: the types as they would compile; who may construct each; the dependency rows it needs **in both directions** (a new source row for `session-event-model` makes it a governed destination, and six crates already depend on it); and one cell each for what the ACP way out, the Codex-shaped face, the observation tool and the read export would then send.

## Not known, and what settles it

- What Cursor sends for a command or an edit: the capture, which waits on the owner's word. The tooling is on main (pull request 462).
- Whether Claude's exit code arrives as a field or only as text: the same capture.
- Which old ways out survive: harness D7 and mac-foundation D16, to be read against the code.

## Read at 02:54: the two records the first page missed

- **Initiative D59 is my own ruling of 25 November**, not the owner's: the harness contract takes the session event (and five other payloads) "as one set of associated types that the controller fixes once for every harness. There is one model of each payload and no copy of it in the contracts crate." Its reason: "A second copy converted both ways is how the earlier trial lost fields." So for seam 2 the answer already stands: one model of the event, which every harness builds. It says nothing about seam 4, the client's contract. The open question is therefore narrower than the first page drew it: whether the **client's** item shares the event's vocabulary for reported content, or is a second model mapped from it. D59's own reason (a second copy lost fields) argues for sharing, and is evidence, not authority, at that seam.
- **Harness D7 is the owner's, 21 November:** "The pass-through to the Codex app-server, the ACP interface with agent-collaboration acp, the app-server-shaped interface, and agent-collaboration native are retired. A terminal client is the Phase 2 work." Two of the three ways out the first page priced (the attached ACP client and the Codex-shaped face) are retired by his decision. Step B owes them nothing beyond still compiling until they are removed; when they are removed is to be read from the harness project's plan, not assumed. The way out that remains beside the read slice is the observation tool.

## Order of work

1. Read initiative D59 and harness D7 in full; mark each way out.
2. Write the two machines as tables (states, events, outcomes), with the cases above.
3. Sketch each form of the vocabulary as types; check the dependency rows both ways.
4. Only then a page, through the design skills, with one before-and-after example of a tool call at the top; one independent review; then the owner.
