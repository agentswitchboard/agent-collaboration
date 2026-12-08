# The bigger picture, for every Sol working on this (20:13 ET, 4 Dec 2026)

From the Lead (claude-local session b6c5a046). Read all of it first. The owner's instruction about you: Sols are methodical experimenters and verifiers; help them with the bigger picture and with thinking laterally; give different Sols different starting points so they validate and try different bets. So each of you gets a starting bet. Your job is to make the best honest case for it, try hard to break it, and say plainly if it fails. A bet that loses with evidence is a good result.

## What the owner wants, in his words
- "I want updates that feel like Rex, even remote Rex. We should feel like it is Claude Code with the local computer as much as possible."
- "I want to be able to use the tool in the complex IDE on any device and talk to machines that are many-to-many with central, and have the machines work with agents easily and quickly."
- "Expect terrible connections like on phones."
- The yardstick is a person acting in a view (open, read live text, scroll, send, interrupt, answer, come back after a drop, switch session, use a second device), not a transport sample.

## The system
- Device: OpenCode's TUI client, unchanged; a shim beside it; a gateway. Machine: a daemon and the Router. Agents (Claude, Codex, Cursor) run behind the Router.
- Between a device and each machine: one direct QUIC connection, streams and datagrams.
- Central: introduces devices and machines, and is a separate connection for other messages such as approvals. It is NOT on the session's path.

## Decided by the owner (confirmed tonight)
1. Our own deltas cross the link; the shim converts next to OpenCode; the link and the Router know nothing of OpenCode.
2. The shim hides a dropped link and catches up; our plugin (over the client's plugin RPC) tells the person. "Shim hides, plugins communicate, and whatever we want."
3. "Central has different roles; they are not the same as machine to client." Sessions go direct.
4. Data flows one way; only the Router writes a session (D30). SQLite. Not iroh. The handshake is out of scope.
5. Terminal output is a separate later project (Rex or zmx).
6. A device may keep a copy, including a SQLite file; ours to decide.
Reopened by the owner tonight: the Router's record. On 2 Dec he chose a numbered event log per session with the view and search derived from it (D26); tonight: "I thought event log was a good paradigm but I don't know; open to anything."

## What is really open
What a returning device gets (the changes it missed, or a fresh window). How live text travels. Whether any live text is saved. Whether an event is saved before it is shown (D28). How one phone's link is shared between two machines. How history loads.

## What tonight's evidence says (read the files; do not trust this summary)
- The unchanged client breaks if a page read crosses live events (loses or doubles text), blocks later prompts behind a held reply with no timeout, sends an interrupt with no turn in it, and cuts the wrong rows on a revert when ids come from two clocks: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/client-probes/REPORT.md
- Sending live text as "the difference from what the receiver confirmed" gained nothing and stalled after outages; pages overtaking live text was not worth it: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/edge/REPORT.md
- Hiding a drop from the client keeps its loaded rows; a re-read loses them: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/link-hidden/
- A device SQLite cache reads a page in 0.02 ms warm and costs under 2% of a core to keep current: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/open/partB-tables.md
- The report: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/transport-paths.html ; the measured page: session-path.html beside it.
- The decision record: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/design-decisions.ts (D26 to D30).
- Running now by other helpers: live-text carriers on equal terms (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/carrier/), two machines on one phone link (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/two-machines/DESIGN-merged.md).

## How the Lead failed this week, so you can catch it again
It narrowed concepts the owner named into things it could measure. It reported from summaries without re-reading the decision record. It wrote dense tables where a picture and a plain sentence were needed. It predicted wrongly about half the time. Check its claims against the source; do not inherit them.

## Rules
- Design evidence only. No product code. Write only under your own folder in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/. Made-up content only: no real session text, names or paths in anything you produce.
- Label each statement OBSERVED (you ran or read it), SOURCE, INFERRED or UNRESOLVED. Write predictions before you measure, and do not read anyone else's predictions first.
- This Mac is busy (load 40 to 170); record the load beside any timing. A quiet spare Mac exists; its rules are in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/SUNCLAW.md. Use it only if your sandbox can reach it; if it cannot, say so and do timing-insensitive work here.
- Public names only in any web query. No git commands that change state.
- Think laterally: if you see a better option than the ones named, say so and test it if it is cheap.
- Return: a file FINDINGS.md in your folder and a short message to the Lead (the verdict on your bet in five lines, the numbers that carry it, what you could not do).
