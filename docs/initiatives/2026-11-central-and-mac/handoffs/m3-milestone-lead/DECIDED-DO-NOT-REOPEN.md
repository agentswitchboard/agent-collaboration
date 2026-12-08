# Decided: do not reopen

Build from these. The owner did say on 5 Dec 13:46 that "all my decisions before are something we can discuss and advocate" ([owner-words.md](../m3-m4-lead-notes/owner-words.md)), so a decision is reopened only with new evidence, as a framed decision page to him, never by building around it.

Sources: [session-stream design-decisions.ts](../../projects/2026-11-session-stream/design-decisions.ts) (ss), [gateway design-decisions.ts](../../projects/2026-11-daemon-gateway-tui/design-decisions.ts) (gw), [initiative-decisions.ts](../../initiative-decisions.ts), [owner-words.md](../m3-m4-lead-notes/owner-words.md). Quotes have spelling fixed; where he picked an option on a page, the option is what is recorded.

## 1. Owner decisions that govern M3, newest first

| Record | What he chose | His words as recorded | Date (ET) |
| --- | --- | --- | --- |
| gw D19 | The "feels local" bar is p90 and p99 of the time the other Mac adds; placeholders (switch +25/+50 ms, next older page +50/+100 ms, live text +25/+50 ms) until the first measured two-Mac run, then he sets the values | Picked "placeholders until measured"; earlier: "We should establish them as p99 and p90 numbers." | 6 Dec 20:02 |
| ss D43 | One authorization model from day one: workspace membership plus named permissions (`read_sessions` in M3, `drive_sessions` in M4); every session row holds its `workspace_id`; reads and search filter by the caller's readable workspaces; revocation ends follows; "in M3 the reader is you alone" is gone | "Yes to 1; it does look like it aligns." | 6 Dec 19:37 |
| ss D41 | The 100 ms is a target in normal running, not a hard limit; when recording falls behind, no new turn or command for that session, a running turn finishes | "Target." | 6 Dec 19:09 |
| ss D40 | Force a save as soon as a lasting event is waiting (not only on the 100 ms tick) | "Sounds good. Pros and cons?" (record: he may revisit) | 6 Dec 19:09 |
| ss D38 | A forced save, batched every 100 ms; losing up to 100 ms of data is acceptable | "I think this is better: every 100 ms, batched, and 100 ms of data is fine to lose." | 6 Dec ~17:20 |
| ss D31 | Search covers what the person typed, the agent's replies, and what each tool was asked to do (not tool output) | "This makes sense to me." | 6 Dec ~17:20 |
| ss D28 | A lasting event reaches readers after it is saved | "After is fine, as we have streaming already." | 6 Dec ~17:20 |
| gw D8 | Numbers now, not "correctness first"; the numbers in the option were not accepted (asked again as D19) | "1 second seems very long." | 6 Dec 11:28 |
| gw D6 | The link's behaviour is explicit state machines tested with Hegel | "But well designed, and a state machine, testable with Hegel and Hegel state machines." | 6 Dec 10:15 |
| gw D5 | A mix: live text pushed, history pulled a page at a time, the transport's own ordering, flow control and cancel do the limiting | "A mix is what we want, I think." | 6 Dec 10:10 |
| gw D4 | No credit ledger of our own | "So no credits. Use Sol to research better methods." | 6 Dec 10:05 |
| gw D7 | History a person scrolls to is wanted on the screen; history is not simply second to live text | "When you scroll up in a TUI we kind of want the history there, right? So it's more nuanced than that." | 6 Dec 07:25 |
| gw D2 | The link is built on tokio-quiche | "Let's settle on that and then move forward." | 6 Dec 07:10 |
| ss D26 | A numbered event log per session; view and search index derived from it; readers stream it through daemon, gateway and client | "What I wanted is an event-log based system that has materialization for searching." | 2 Dec |
| ss D16 | Every item carries the Router's own UUIDv7, never changing; the agent's id kept beside it | "We can keep the provider id and still also have our own ordered UUIDv7, no?" | 2 Dec |
| ss D27 | Plain JSON bodies now; every event names its format version and body encoding | "We can leave plain rows if we can design a future-forward system." | 2 Dec |
| ss D30 | Session data flows one way; only the Router writes; other copies derive from it unless a measured performance problem requires otherwise | "We should use one-way dataflows for this daemon system ... The Router writes." | 2 Dec |
| ss D32 | The session log is its own database file with its own single writer | Picked "Its own database file, with its own single writer" | 2 Dec |
| ss D20 | One shared definition of what an agent reported; do not interfere with the harness's own state and logs | "This is good, but don't interfere with the harness's operations and how it stores its own internal state and session logs." | 1 Dec |
| ss D21 | The first-generation log design (its R1 to R20, M1 to M10, V1 to V10, DEL-01, 02, 05) is retired; never reuse those ids | "Yup." | 1 Dec |
| ss D22 | Frames up to 512 KiB, items up to 384 KiB (finished output 64 KiB: first 48, last 16; running output latest 16 KiB; raw input 64 KiB; all diffs 192 KiB) | Picked that option | 1 Dec |
| ss D23 | Nothing lets go of a kept view in M3 or M4; decided later with log shipping | "We won't build pruning now; we're going to have to figure out the log shipping." | 1 Dec |
| ss D18 | The Router's kept view stands while whole; the agent's replay fills it only when there is none or it is in doubt | Picked that option | 26 Nov |
| ss D1 | The Router keeps its own log of every session it runs, and readers read it | Picked A | 26 Nov |

Superseded, do not build from: ss D17 (view as latest-state rows) by D26.

### Owner words that govern M3 but are not typed decisions

From [owner-words.md](../m3-m4-lead-notes/owner-words.md):

| Words | Date (ET) |
| --- | --- |
| The TUI is fixed; our plugins are the only addition ("Yes TUI (only plugins for effect RPC is extra)") | 5 Dec 13:49 |
| No fork of quiche, tokio-quiche or quinn; public interfaces only ("Yes, no fork."; "Public interfaces") | 5 Dec 10:28, 10:29 |
| Not iroh; the handshake is out of scope; SQLite ("Fixed by him" list; Central introduces and sessions go direct is on the same list, undated) | 2 Dec 08:43, 09:34 |
| Shim types generated from Rust (specta to TypeScript and JSON schema) | 2 Dec 08:04 |
| "Live streaming can live save to SQLite"; a retired design does not retire the requirement it met | 6 Dec ~11:54 |
| Every item has our UUIDv7 with correlation; gateway commands carry correlated ids | 6 Dec 18:24 |
| The "no data loss against the harness log" requirement is withdrawn ("so then let's not do that") | 6 Dec 19:28 |
| Plugins: "we can build plugins later, but it has nothing to do with send" (the Lead did not read this as moving plugins out of M3; see OPEN file) | 6 Dec 20:03 |

### M4 owner decisions the M3 build must leave room for

| Record | What he chose | Date (ET) |
| --- | --- | --- |
| gw D20 | Enter = send now: starts a turn if idle, steers the running turn ("Enter is steer, or send; queueing is its own key.") | 6 Dec 20:02, 20:03 |
| gw D18 | Prompts larger than one frame go in pieces, built in M4; total limit not chosen ("based on a heuristic or relation, not some arbitrary 20 MiB") | 6 Dec 20:02, 20:04 |
| ss D33 | A command's receipt is an event in the session's log (not the Lead's recommendation) | 6 Dec 19:56 |
| ss D35 | A queued prompt across a Router restart is kept and paused until you act | 6 Dec 19:56 |
| ss D37 | After you stop a turn, queued prompts wait until you send | 6 Dec 19:56 |
| ss D42 | Fork, rename and rewind are in M4 ("I need to actually use the TUI, so it needs to be functional.") | 6 Dec 19:56, 19:57 |
| ss D44 | The Router makes a user message's id; his Mac makes the send id; no outbox in M4 ("Yes, makes sense.") | 6 Dec 19:47 |

## 2. Initiative-level decisions the records cite

| Id | One line |
| --- | --- |
| initiative/D127 | Owner, 6 Dec 13:29: the post-M2b map (M3 read, storage, search; M4 driving; M5a to M7) and eight stub homes, including sessions DEL-22, DEL-23, gateway DEL-08 in M3 |
| initiative/D123 | Owner, 6 Dec: Central checks concrete WorkspacePermission variants, not role names; roles, permissions and policy kept separate |
| initiative/D116 | Owner, 4 Dec: two-level roles with strict `workspace_members`; even the Org Owner must join a workspace before reading it |
| initiative/D104 | Owner, 30 Nov: no shortcuts; live streaming to the TUI turns on only after Central sessions and approvals are done (sessions DEL-03, approvals DEL-08) |
| initiative/D92 | Owner, 27 Nov: access to a session is the intersection of person and workspace membership; leaving a workspace revokes it |
| initiative/D13 | Owner, 23 Nov: a client attached to a session can answer its approvals through Central as the signed-in person |
| workspace-collaboration/D8 | Owner, 6 Dec: attaching a machine to a workspace needs both org AllowMachine and an active Workspace Manager; org owners keep a kill switch |

## 3. The design Lead's agent decisions M3 rests on

Session stream (ss):

| Id | One line |
| --- | --- |
| ss D39 | A lasting event is confirmed and shown only after the forced batch holding it succeeds; one batch holds event, head, view row, search entry and draft removal |
| ss D29 | Live additions sent at most about ten times a second; text so far also saved at intervals (revised 6 Dec) |
| ss D24 | No separate doubt state: the log's last number is the marker; a restart marks open turns and items interrupted |
| ss D25 | The harness makes the item body; the session hub alone gives ids, places and reading positions |
| ss D19 | The kept-view tables are not built; the event log's tables are drawn in the program design |
| ss D15 | An item's place is fixed when first seen |
| ss D14 | The Router falls back to "other" for a kind an older client does not know, keeping id, place and group |
| ss D13 | A tool's action is one of a closed set, or "other" with the raw input |
| ss D11 | The in-memory history and attach stay; reading by number is added beside them |
| ss D10 | Two new crates: the types, and the log's files; the writer lives in session-events |
| ss D9 | Session tables, saved states and operations are designed in the Sessions project |
| ss D8 | Each piece is its own record at first; joining, splitting, compressing come later when measured |
| ss D6 | A later reader gets the events as shown; nothing is decoded again |
| ss D5 | The first build changes no harness, harness contract or session state machine |
| ss D36, D45, D46 | M4: three distinct Router verbs (start, steer, auto); D45 not applicable under D44; a stop is sent once from memory when the disk cannot write |
| ss D7, D12 | Superseded by D28/D38/D39 (readers now wait for the save): do not build from them |

Gateway (gw):

| Id | One line |
| --- | --- |
| gw D1 | The TUI's shim turns items into screen rows; gateway and daemon only carry items |
| gw D3 | Stock tokio-quiche with BBR v2, public interfaces only; the draft's quinn source is replaced |
| gw D9 | Reconnect one connection at a time for the first link |
| gw D10 | The first link sends no history nobody asked for |
| gw D11 | The Router answers pages; the daemon keeps no copy of history |
| gw D13 | One control stream, plus one gateway-opened stream per follow and per page request; cancel = stop that stream |
| gw D14 | Three places decide order, all reading one table of classes; nothing else ranks |
| gw D15 | Fixed windows; history kept under half the connection window less a reserve |
| gw D16 | Five pure state machines; M3 builds connection, follow, page, offer; commands specified now, built in M4 |
| gw D17 | Under the simulated network the transport is a stand-in; quiche itself is proven only on real sockets |
| gw D21 | A required refresh does not promise to keep the scroll position; our plugin says so |
