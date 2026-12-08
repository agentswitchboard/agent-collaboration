# Seam requests from the M3/M4 design Lead to other projects (6 Dec 13:51 ET)

For the Initiative Lead to route. I edit none of these projects' files. Basis: `tmp/2026-12-06-deliverable-map/MAP.md` (survey, file and line for each claim) and `ASSIGNMENT.md` (which deliverable owns which promise). The owner's instruction: all M3/M4 deliverables well mapped out; my stated default to him: for M3 deliverables in other projects I specify the seam and that project's Lead owns the inside.

## 1. Mac cutover: the read slice (DEL-11 types, DEL-15 serving)
Today R43 and V10 (`projects/2026-11-mac-cutover/design.ts:304, 326, 330, 334`) say: the calls are inspect, load and watch; a watch delivers history, then exactly one end-of-history marker, then live; a position from before a restart gets "start again"; pending approvals are "unavailable". The M3 design the owner is reviewing needs instead (candidate contract: `tmp/2026-12-06-gaps/sol/CONTRACT.md`; page: `projects/2026-11-session-stream/m3-part-1-sessions-and-storage.html#reads`):
- five calls: inspect; a page (newest, older than a place, around a place) pinned at event N; follow (after N the first time, after an exact position on resume); search; waiting approvals as the log saw them at N;
- one set of endings: success, refused (no existence leak), start again, unavailable, cancelled or timed out;
- a position from before a restart IS honoured in a history that was saved (the log is in M3);
- the address is machine id + session id + attachment generation on every call;
- DEL-15 serves only to a caller holding a valid person ticket (sessions DEL-23): read scope in M3, drive scope in M4.
Session-stream DEL-14 owns what the calls mean; Mac cutover DEL-11 owns the exported Rust types (and the generated TypeScript and JSON schema); DEL-15 owns serving them. New needs to state: mc DEL-15 needs sessions DEL-23.

## 2. Sessions: DEL-22 (a person lists sessions), DEL-23 (the person ticket)
What M3 needs from each: DEL-22 returns, for the signed-in person, each readable session with its machine id, session id, attachment generation, title and state; the TUI's session list and title filter are answered from it (never over the link). DEL-23: a short-lived signed ticket naming person, workspace, machine, scope (read or drive) and a membership generation, refreshable, revocable within a stated bound; the daemon and the Router verify it on every read and, in M4, on every command.

## 3. Approvals: DEL-16 (approvals waiting on one session, for one person)
What M3 needs: for one session address and the signed-in person, the requests now waiting (opaque id, kind, state, times), never the offer's secrets, with "unavailable" distinct from "none". What M4 adds: the answer goes to Central as the person (initiative D13), same request twice returns the saved result (approvals R2).

## 4. The milestone page
`milestones.html` M4 row still lists session-stream DEL-13 (it is M3) and omits daemon-gateway-tui DEL-05 and DEL-11 (helper's reading at 13:40, file time 13:38). Its M3 row describes mac-cutover DEL-11 as "(inspect, page, follow, search)", which that deliverable's file does not yet say (see 1).

## 5. New needs between deliverables that the delivery files should state
session-stream DEL-14 needs DEL-13. Gateway DEL-02 needs gateway DEL-08, sessions DEL-22 and DEL-23, approvals DEL-16. Gateway DEL-05 needs session-stream DEL-15. Session-stream DEL-16 needs session-stream DEL-15 and gateway DEL-05 and DEL-11. Gateway DEL-11 needs approvals DEL-16. (The session-stream and gateway ones are mine to write; listed so the map agrees.)
