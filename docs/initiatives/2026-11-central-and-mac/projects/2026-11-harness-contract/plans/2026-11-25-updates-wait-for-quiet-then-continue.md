# Harness project · Updates wait for quiet, then the Router continues what it cut (D57, D58)

Written by the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`), 25 November 2026, 22:30 EST. A plan, not yet a commission: nobody is seated on it. It builds on part two of the harness contract and is ordered after it.

## The two decisions this builds

Owner, 25 November 2026:

- **D57.** An update of the Router waits until no turn is running. There is a limit on the wait, and a way to do it now.
- **D58.** After an update the Router loads again each session it cut and sends it one input written by the Router: interrupted by an update; continue. It never sends the old prompt again.

His words behind them: "so no way to update a Router without killing all harnesses and sessions?"; "an update should restart any running session"; "for updates yeah this is what we want to do".

## What the code does today

From the evidence file `../../../evidence/2026-11-25-reading-and-checks/move-and-updates-inventory.md`, part 2 (a helper's reading of main `6f6e1684d`; every line cited there). The Lead read `lifecycle_owner/update_activation.rs:140-180` and `lifecycle_convergence.rs:241` earlier today; the rest of this table is the helper's reading and is marked so.

| Command | What it ends | Read by |
| --- | --- | --- |
| `codex-router host restart` | Everything: every ACP adapter, Codex's app-server, the proxy; then the Host replaces itself with the installed version in the same process | Lead (the replace step); helper (the rest) |
| `codex-router host app-server update` | Codex's app-server, when the update changed it. If Codex's schema changed too, the whole collaboration runtime is rebuilt and **every ACP adapter ends as well** | helper |
| `codex-router host app-server restart`, and the automatic recovery after the app-server exits | Codex's app-server; the ACP adapters under the same schema condition | helper |
| `codex-router host router restart` | The proxy only. No harness process ends, but model traffic in flight through the proxy is cut | helper |
| `codex-router host stop`, and the stop signals | Everything, and nothing comes back | helper |

Four facts decide the design:

1. **Nothing asks whether a turn is running.** Admission of a replacement checks the executable and the ports, then tears down. No call answers "is any turn running, on any harness" today. ACP's side can answer per session (`ExternalProviderSupervisor::owner_session_activity`); Codex's side can list loaded threads with their active turns (`ListLoadedThreads`), which includes turns that Codex desktop or the Codex CLI started on the shared socket.
2. **Nothing replaces the Host by itself.** Homebrew changes the file on disk; a person then runs `host restart`. The Host only reports that the installed and the running version differ.
3. **A running turn is told nothing.** On ACP it sees its connection lost: the turn is abandoned, work that may have been handed over is saved as "outcome unknown", inputs waiting in the queue end as not sent. On Codex nothing is settled per thread.
4. **Nothing is loaded again at start.** After a restart a session is loaded only when somebody asks: an explicit load or resume, or a message that is allowed to load it.

One thing found on the way, not part of this piece: the README (lines 187-191) says a changed managed Codex update replaces the Host; the code keeps the Host and restarts the app-server.

## The independent review, 25 November, 22:46 EST: not ready, five findings, all accepted

The review is `../../../evidence/2026-11-25-reading-and-checks/review-move-and-updates-plans.md`, plan 2. **This plan is not to be seated as written.** It was a plan only tonight; the revision comes with part two. What the next version must settle:

1. **"Quiet" needs a full count and a last fence** (finding 7). ACP's per-session snapshot reports "not loaded" for a session that is closing or loading, and a turn can be on its way in before the snapshot shows it. Codex's loaded-thread list is paged and must be read to the end with each thread's status. An incomplete page, a retired generation or a failed query is "unknown", never "quiet". Between the last count and the teardown there must be a short fence so that no new turn enters; and the Router cannot fence Codex desktop or the Codex CLI on the shared socket, so a turn one of them starts in that moment can be cut. **That limit is real and will be reported to the owner with the revised plan.** The command table is also corrected: an app-server update can end the ACP adapters too when Codex's schema changed, and that is known only after the new app-server is ready, so the count for it covers every runtime; and a proxy restart ends no harness, so it cuts nothing unless a turn is shown to have been interrupted.
2. **The hand-over to the new process needs a named carrier** (finding 8). The replacement inherits the lock on its standard input, which is therefore taken. The plan names a separate private, versioned, one-use carrier, who reads it after the lock is checked, how child processes cannot inherit it, and what a missing or mismatched one means (no continuation). The in-process app-server restart needs its own batch. The failure table is completed for each irreversible stage: collaboration stopped but the app-server's stop timed out; Codex gone and the proxy's stop failed; the replacement failed to start after everything was stopped.
3. **A cut turn must be settled before its session can take the continuation** (finding 9). My version left the cut operation "outcome unknown". Main refuses later inputs to a session with such a row until it is reconciled, so the Router's own "continue" would have been refused. The cut is something the Router knows for certain, while what the harness did before it stays unknown. The saved record already has a disposition for "ended without reconciliation, effect as recorded" (`record_not_reconcilable`, `provider_operation_store.rs:587-593`, a helper's reading). The Lead's intention is to use it for the exact cut operations and add no saved value; if that proves untruthful, a new saved value is the owner's to approve. No general way round "outcome unknown" is added.
4. **One continuation for one cut** (finding 9). The continuation's identity is bound to the update and the cut session and turn, and goes through the existing admission and custody path, so a repeat is recognised and an uncertain hand-over is never retried under a new identity. It is sent only into a session confirmed restored and idle; if a person or another client loaded it or started a turn first, the continuation is dropped with a stated reason, never steered or queued. Both the restore and the hand-over check the link to central at that moment, not a remembered "connected".
5. **The command itself** (finding 10): one update identity; what a second command and a dropped caller do; how a caller sees the result after the Host has replaced itself; the command-line waits today are 150, 40 and 30 seconds, shorter than a ten-minute limit; the injected clock decides eligibility and the limit.
6. **Proof** (finding 11): an admission exactly between the count and the teardown; a Codex client starting a turn at the same moment; a paged busy list and an unreadable one; both outcomes of a schema rebuild; the limit expiring as a turn starts; a proxy-only restart and an update that changes nothing, with no continuation invented; a manual restart racing the continuation; central dropping after the restore and before the hand-over; one update's batch replayed, and two distinct updates each continuing its own cut; partial teardown; the replacement failing to start. "A continue sent twice after two updates" in my list was wrong: two updates that cut two turns rightly send two.

Who owns what while the controller moves: the Host starts an update and carries the hand-over; the fence, the settlement of the cut and the admission of the continuation sit behind a neutral boundary of the controller, so this piece does not put session logic back into the Host.

## What must be true afterwards

1. **Which commands wait.** `host restart`, `host app-server update`, `host app-server restart` and `host router restart` wait for quiet before they end anything. `host stop` and the stop signals do not: a stop is not an update, and nothing comes back after it. The automatic recovery after an app-server exit does not wait either: the process is already gone.
2. **Quiet** means no turn is running in any session on any harness the command would end, counting Codex turns that another client started on the shared socket. For `host router restart` it means no turn is running at all, because every harness's model traffic passes through the proxy.
3. **The wait.** The command answers at once that it is waiting and for which sessions, and can be watched. It proceeds at the first moment of quiet. The Router keeps taking work while it waits: it does not hold or refuse new prompts, so a busy Router may never be quiet, and then the limit decides.
4. **The limit and "now".** When the limit passes, the update goes ahead and cuts what is running. `--now` skips the wait. `--wait <duration>` sets the limit; the default is ten minutes. (The number and the flag names are the Lead's; reversible.)
5. **What "cut" records.** At the moment it goes ahead with turns running, the Host notes which sessions it is cutting: the session, its harness, the turn. For a Host that replaces itself, the note is handed to the new process as part of the replacement itself, the way the lock already is. **No new table and no new saved column.** If the replacement fails or the machine goes down in that moment, the note is lost and those sessions are simply unloaded, as today.
6. **Continue.** When the new Host (or the new app-server) is ready and the link to central says "connected", the Router loads each noted session through the harness contract's open, and sends it one input of the kind the Router itself writes (`MessageContent` kind `router` exists): "Your turn was interrupted by a Router update. Continue." That starts a turn. The old prompt, and anything that was waiting in that session's queue, are not sent again; their callers were already told "not sent" or "outcome unknown", as today.
7. **Only sessions the Router manages are continued.** A Codex thread that Codex desktop or the CLI started is counted for quiet (the update would cut it) but the Router does not write into it afterwards. (Lead's choice; say so in the command's output.)
8. **A session that cannot be loaded again** (its harness offers no load or resume; its saved record is gone; central refuses) is reported with its reason by the command and in status, and nothing is sent to it.
9. Every refusal and every "could not" in this piece says why and what is valid, as the harness contract's refusals do.

## What it needs first

- **Part two of the harness contract**: "open" for a restore goes through the contract, so the continue step is written once for every harness.
- **The answer to "is any turn running"** as one call on the controller, fed by each harness. For ACP the snapshot exists. For Codex it is the loaded-thread list. This is new code; it stores nothing.
- **The link to central connected** before any session is loaded (the owner's rule: no session request while central cannot be reached).

## What is not decided here, and whose it is

| Question | Whose | Until then |
| --- | --- | --- |
| Should the Router replace itself when it sees a newer installed version, with no person running `host restart`? | The owner's: it changes who starts an update | It does not. A person or an agent runs the command |
| Should new prompts be held while an update waits, so that quiet is reached sooner? | The Lead's; reversible | They are not held (point 3) |
| The wording of the Router's input, and whether it names the version | The Lead's | As in point 6 |
| A Host that crashes, or is stopped and started by hand: are its cut sessions continued too? | The owner's: D58 says "after an update" | No. Only an update continues what it cut |

## Proof this piece will owe (to be turned into a Verification Design with the plan review)

- A turn running on each harness; the command waits, says for which session, and proceeds when the turn ends: zero turns cut.
- The limit passing with a turn still running; the turn is cut; after the update that session is loaded and receives exactly one Router-written input, and the old prompt is never written again (counted at the scripted harness).
- `--now` with a turn running: the same, with no wait.
- A session that cannot be loaded: reported with its reason; nothing sent.
- The replacement failing after the note was made: sessions are unloaded as today; nothing is sent twice at the next start.
- A Codex turn started by another client: counted for quiet; not written into afterwards.
- `host stop`: no wait, no continue.
- Wrong builds: the update going ahead while a turn runs and the limit has not passed; the old prompt sent again; a continue sent before the link is connected; a continue sent twice after two updates in a row.
