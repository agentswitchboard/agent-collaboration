# A second assignment: saved before shown, or shown before saved?

First, the rule that cut off several Sol turns tonight, yours included at about 19:04: **call no MCP tool** (no deepwiki, no mcp__ anything). A tool call that asks for approval ends your turn. Use the shell. The owner is asleep until 05:00 and asked for work to run through the night: decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS-2.md by 04:15 even if partial.

## Where your first findings went
Your result stands on the report: the numbered event log holds, folding a replay does not earn its place, the bound belongs in bytes. The owner has not reopened it further.

## The decision this feeds
One decision has been open with the owner since 2 December (D28 in /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/design-decisions.ts, around lines 381-456): does the Router save an event to its log before any device is shown it, or show first and save after? He will be brought it as a drawn brief at 05:00. Tonight changed what rides on it. The design that emerged leans everywhere on one number per device, "applied up to N", where N is a position in the Router's log:
- A returning device resumes from N on a fresh connection (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round2/FINDINGS.md).
- The machine holds history back with a window measured from N (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-holdback/FINDINGS.md).
- A device reopening after a kill paints from its own store at N and takes the changes after N (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round2/FINDINGS.md); it must not show a mixture of two histories (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round4/FINDINGS.md).
- Two devices agree on order because the log's order is the only order (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round3/FINDINGS.md).
If the Router shows an event before saving it and then dies, a device can hold N beyond anything the log contains.

## Your starting bet
**Saved before shown costs nothing a person can feel: with grouped commits the live path pays well under 5 ms at the worst 1 in 100. Shown before saved creates a failure the rest of tonight's design cannot absorb cheaply: after a Router crash a device is ahead of the record.** Make the best honest case, then try to break it. If shown-before-saved can be made safe cheaply, say how; that is as good a result.

## Do (your record harness; SQLite with the settings you used before; made-up content)
1. predictions-2.md first.
2. The cost of saving first, on the path live text takes: lasting events only (live text additions are not saved, D29), then with a "whole item saved when finished" write, at the agent's real cadence, beside action writes and a slow reader on the same file. Per event and with group commit over 1, 5 and 20 ms. Typical, worst 1 in 100, worst seen; with fullfsync off and on, since a phone-facing design should know what real durability costs on this Mac's disk. Include the 31 to 67 ms maxima you saw earlier: what causes them (checkpoint?) and can they be kept off the live path?
3. The failure of showing first: kill the Router process between "shown" and "saved" at each point in a turn (mid-text, at an item's end, at a tool result, at a permission request, at an action's outcome). After restart: what does the log hold, what position does a device hold, and what happens when that device resumes from its N? Show the wrong outcomes concretely (a permission the device shows that the Router has no record of; an action outcome the device saw that the Router will now decide differently; a position beyond the log's end).
4. Ways to make show-first safe, each tested against step 3: (a) a record incarnation number that changes on every Router start, so a device ahead of the log is told to reset to the log's end; (b) show-first only for things that are not in the log anyway (live text additions), save-first for everything that gets a number; (c) the device treats shown-but-unconfirmed events as provisional until a "saved through N" mark arrives. Cost in messages, state and what the person sees after a crash.
5. The middle that D29 already implies: live text additions are shown and never saved; the finished item is saved whole. So what exactly is the "event" D28 is about? List every kind of event in a turn and say for each whether it is numbered, whether order between it and its neighbours matters to a second device, and which side of D28 it can live on without harm.
6. Lateral: does saving first let us delete anything from tonight's design (a guard, an incarnation number, a provisional state)? Does showing first buy anything a person would notice once group commit is in?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/FINDINGS-2.md: verdict on the bet first, then a recommendation the owner can read in five lines with what each side gains and costs and who pays, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
