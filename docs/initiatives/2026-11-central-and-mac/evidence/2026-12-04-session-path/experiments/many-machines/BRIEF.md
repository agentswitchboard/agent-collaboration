# An eighth assignment: one client, sessions on several machines

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 7 is accepted. I reran three cells (Home with progress, End during Home, the separate view of the start) and opened index.tsx:979-990 and :1580-1583: same outcomes. It is on the report: the unchanged client is already honest about Home; what is left to build is a progress count and a cancel that reaches the machine.

## Why this
The owner's words: "I want to be able to use the tool in the complex IDE on any device and talk to machines that are many-to-many with central." Every client test tonight had one machine behind the shim. OpenCode's client talks to one server. So the shim has to make sessions on several machines look like one server, and nobody has looked at what the unchanged client does with that: one list, ids made on different machines with different clocks, one machine unreachable while another is fine, an action that must go to the right machine.

## Your starting bet
**The shim can present sessions from several machines as one server to the unchanged client with no client change: one merged list, stable ordering, per-session truth about which machine is reachable, and every action routed to the machine that owns the session, with nothing crossing over.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round8/).
2. Source: where the pinned client assumes one server (file and line): how it lists sessions, what it keys them by, how it sorts, what it does with ids, project or directory scoping, the "current" session, and anything global (models, agents, config, permissions) that differs per machine.
3. In the real client, with your shim fronting three fixture machines (made-up sessions, two with clocks five minutes apart, one with ids that collide with another's on purpose): the session list; opening a session on each; switching among them; a prompt, an interrupt and a permission answer on each, checked at the fixture for which machine received it.
4. One machine unreachable: what the list shows for its sessions, what opening one shows (the held window from round 6), what happens to an action aimed at it, while sessions on the other machines keep working. Then it returns.
5. Things that are per machine but the client treats as one: the model and agent lists, the working directory, the client's own "new session" (which machine does it land on, and how would the person choose with the client unchanged: a plugin command, a project per machine, something else you find).
6. Collisions and clocks: two sessions with the same id on different machines; the client's time-ordered ids across machines whose clocks disagree (your earlier round showed a revert cutting by id order). What the shim must rewrite, and whether rewriting ids breaks anything the client sends back.
7. Gate rows with failing controls for whatever works.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round8/FINDINGS.md: verdict on the bet first, then one table (what the client assumes is single, what the shim must do, works unchanged or not), then the unreachable-machine case as the person sees it, then what cannot be done with the client unchanged. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun.
