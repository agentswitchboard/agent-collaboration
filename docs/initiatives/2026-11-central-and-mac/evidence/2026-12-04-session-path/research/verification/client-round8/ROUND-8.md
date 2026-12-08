# An eighth assignment: can the unchanged client honestly show "stale", "slow", "unknown"?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial.

Round 7 is accepted. I ran the gate myself on both clients: pin 29 of 29; newest upstream 23 pass, 5 fail, 1 review. My own content receipt matched every exactness claim, and I opened the 16 MiB limit in the client's source. It is on the report with a drawing of what the shim must do with a large item.

## Why this
Three results tonight end in the same unproven sentence: "the view is marked stale and read-only, with a retry" (the way back to live text); "an action's fate is unknown" (a Router killed around an action); "the link is slow, the link is down" (liveness, being measured now). The owner's rule is that a dropped link is shown through OpenCode's plugins, with the client unchanged. Your reopen round showed a label and disabled actions from a prototype plugin when offline at startup. Nobody has shown these states appearing and clearing while the person is in the middle of using a session.

## Your starting bet
**A plugin plus the shim can show all of these states truthfully in the unchanged pinned client, without touching its source: a visible label, input held back where it must be, a retry the person can press, and a clean return to normal, with no stale flash and no lost draft.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round8/).
2. Read in the pinned vendor copy what a plugin can do to the session screen: where it can draw, whether it can disable or intercept the prompt's submit, show a banner or status, add a key or command, and react to an event from the shim. File and line. Separate public plugin interface from internals, as in round 6.
3. In the real client, drive these while a session is open and live text is flowing: (a) live text stalls for 3 s then resumes; (b) it stalls and does not resume, the view goes stale, the person presses retry, it recovers; (c) the same but the retry fails; (d) the person has typed a draft and presses Enter while stale; (e) an action was sent and its fate is unknown, then becomes known as done, and separately as not done; (f) the link is slow but alive.
4. For each: what the person sees at each moment (capture the pane), whether the label is true at every sample, whether input was held back or queued and what happened to the draft, and whether anything flashed or jumped on return. Measure label-on and label-off delays from the shim's signal.
5. What the plugin cannot do, and the least the shim can do instead (for example refusing the submit at the HTTP layer with an error the client shows well: check how the client renders each error it could be given).
6. Add gate rows for whatever works, with failing controls, and run the gate on the pin and on the newest upstream.
7. Lateral: is there a state the client already has that says this honestly (its own reconnecting or offline indication), which we could drive instead of inventing one?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round8/FINDINGS.md: verdict on the bet first, then one table (state, what the person sees, input, how it clears, public or internal), then what cannot be done unchanged. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun.
