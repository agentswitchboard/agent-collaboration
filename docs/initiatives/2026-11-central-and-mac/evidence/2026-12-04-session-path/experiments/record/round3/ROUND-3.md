# A third assignment: did my action run? A Router killed around something that cannot be undone

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS-3.md by 04:00 even if partial.

Round 2 is accepted. I reran all 32 kill cases (byte-identical), the checkpoint check (same direction) and the 16-cell timing suite (typical agrees; my slow 1 in 100 was 29 to 31 ms on the ordinary setting against your 8 to 13, with COMMIT itself under 10 ms: the tail is the machine, and I said so). The owner's brief is drawn on the report from your results.

## Why this
Your round 2 said it in one line: a save of the transcript cannot make an external side effect atomic. The owner's decision D32 keeps a separate operations file for exactly this. The challenger named the untested case: a Router killed around an action that reaches the outside world (a prompt handed to the provider, an interrupt, a permission answer that lets a tool run). On a phone with a bad link the person will press the button, lose the connection, and come back asking one thing: did it happen? Nobody has shown what the Router can truthfully answer at each point, or what the person should see when the truth is "nobody knows".

## Your starting bet
**With an intent written before the effect and an outcome written after, every kill point resolves to one of three honest answers (did not happen, happened, may have happened), a retry with the same id never causes a second effect, and "may have happened" is rare enough to show plainly instead of hiding.** Make the best honest case, then try to break it.

## Do
1. predictions-3.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/).
2. Read D32 and the related rules on the session-stream specification (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/specification.html and design.ts) for what is already decided about the operations file. Quote, do not paraphrase from memory.
3. Model the path of one action with a fake provider you control: device sends with an id; Router writes intent; Router calls the provider; provider acts; provider acknowledges; Router writes outcome; Router writes the transcript event; Router replies. Kill the Router (real SIGKILL, as in round 2) at every gap, and separately make the provider act but lose its acknowledgement, and act twice if asked twice without an id of its own.
4. For each kill point and each action kind (send a prompt, interrupt, answer a permission, revert): what the operations file holds on restart; what a retry with the same id returns; whether the effect happened zero, one or two times; what the two devices show; whether the transcript can be repaired from the operations file.
5. The "may have happened" window: how wide is it in time for each action kind, what would narrow it (asking the provider whether it has seen this id; a provider-side idempotency key), and which providers' public interfaces offer that (public documentation only, fetched with curl; say which you could not confirm).
6. What the person sees: propose the smallest honest set of states for an action on the device (for example sending, confirmed, failed, unknown) and what each permits (retry, nothing, a warning). Tie "unknown" to what clears it.
7. Lateral: is there an action kind where the safe answer is to refuse a retry and ask the person?

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/FINDINGS-3.md: verdict on the bet first, then one table a person can read (kill point by action kind: what is true, what a retry does, what the person sees), then what must be built and what it costs. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command I can rerun.
