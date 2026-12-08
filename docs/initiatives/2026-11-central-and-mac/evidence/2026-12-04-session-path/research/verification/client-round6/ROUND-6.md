# A sixth assignment: does any of this survive a client update?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:15 even if partial.

Round 5 is accepted. I read history.ts:46-49 myself (cancel leaves the stored scroll) and reran two native cases: the base case parked in history with no live text, and with our plugin owning End it stayed at the bottom. It is on the report, with a note that this is worth reporting to OpenCode.

## Why this
The owner decided the client stays unchanged, with a shim beside it and our plugin for what the person must be told. Everything you have proven tonight is pinned to one commit of the client (521ceac) and one Bun (1.4.4): the fence leans on how one runtime orders timers; the End fix leans on one function's stored scroll; the mouse hook on one widget's name; the plugin on its interface. The client is someone else's project and it will change. If the guarantees have to be rediscovered by hand at every update, "unchanged client" is not a stable decision. Nobody has tested that.

## Your starting bet
**The guarantees can be carried across client updates cheaply: one command runs all of them as pass or fail, and against a newer upstream commit most still pass, with every break caught by the suite and not by a person.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round6/).
2. The list: every guarantee the shim and plugin owe the unchanged client, from the first probes (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/experiments/client-probes/REPORT.md) through your five rounds and the return Sol's reopen work (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-return/round2/FINDINGS.md). For each: the client behaviour it depends on (file and line at 521ceac), whether that is a public interface, a documented behaviour, or an internal detail, and which of your drivers proves it.
3. One command: assemble the data-layer drivers into a single run with a table of pass or fail per guarantee, each with its deliberate failing control. Say how long it takes. Native cases in a second, slower tier.
4. A newer client: fetch the newest upstream OpenCode source as a tarball with curl into your own folder (public repository; do not touch the vendored copy or any git state), and the commits in between if the log is available that way. Run the data-layer tier against it. Report: which guarantees still pass, which fail, which cannot run because an interface moved. For each failure say whether the client's change is a behaviour change we must follow, or a bug fix that removes our need for a workaround (the End fault may be fixed upstream, for one). If the newest source will not build tonight, say exactly why and do the comparison by reading the diff of the files your guarantees depend on.
5. How fragile, in numbers: of the dependencies in step 2, how many are public interface, how many internal; how many of the internal ones changed between the pin and the newest commit, and how often those files change (commits touching them in the last 90 days, from the public history if you can fetch it).
6. What would make it cheaper: which two or three small things, if OpenCode offered them as supported interface, would turn the most internal dependencies into public ones (a callback after a read is applied, a scroll anchor a plugin can set, a flush interval option, a semantic "return to live" event)? These are candidates to propose upstream; do not write the proposals, list them with what each would retire.
7. Lateral: is there a version of "unchanged client" that is honest about this: pinning the client and upgrading on our schedule behind the suite, against tracking upstream? What does each cost the person using it?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round6/FINDINGS.md: verdict on the bet first, then the fragility numbers, then the list of upstream asks, then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
