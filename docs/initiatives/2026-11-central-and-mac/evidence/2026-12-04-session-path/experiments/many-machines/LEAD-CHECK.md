# Lead check: one unchanged client, sessions on several machines (return Sol, round 8)

Checked 2026-12-05 01:36 by the M3/M4 Lead. The Sol's findings are in FINDINGS.md. Its links into `native/runs/` and `code/` point at the working folder `tmp/2026-12-04-experiments/sol-return/round8/`; the screens of two offline runs are copied under `screens/`.

## What I did myself

1. **Reran five cells in the real pinned client** (`bun .../round8/run.ts <cell>`), machine load 50 to 54 at the time. Outcomes, not timings:

| Cell | Mine | The Sol's |
|---|---|---|
| qualified | list and screen order Atlas, Birch, Cedar; each machine received only its own prompt, interrupt and permission answer; a permission id under the wrong session refused | same |
| raw-collision (control) | Birch chosen, Atlas opened, and the prompt meant for Birch reached Atlas | same |
| offline-refreshing | draft kept through the outage; prompts to Atlas and Cedar landed while Birch was unreachable; Birch got no prompt; the missed row appeared once on return | same |
| offline-unguarded (control) | with only the label and no refusal, the prompt showed as accepted for a machine marked unreachable | same |
| row-presentation | a revert kept 4 of 4 earlier rows and was translated back to the machine's own row id | same |

2. **Opened the client source** at the pinned commit 521ceac0 (`vendors/opencode`):
   - `packages/client/src/solid/data.ts:125-146`: sessions, messages, permissions and forms are all kept by session id alone; there is no machine in the key.
   - `data.ts:353-355`: the session list is sorted by each session's own "updated" time.
   - `data.ts:1274-1279`: a revert removes every row whose id is not less than the cut, comparing ids as text.
   - `packages/tui/src/component/dialog-session-list.tsx:251-253`: choosing a session navigates by its id and nothing else.
   - `packages/tui/src/config/new-session-location.ts:3-15`: a new session goes to the launch location, or to the current one when set to inherit.

## What I accept

- The shim can show sessions from several machines to the unchanged client as one server, provided every session, project, directory, permission and row id it hands the client is made unique per machine and mapped back on the way out. Without that, two machines with the same session id cross: the test sent a prompt to the wrong machine.
- An action is bound to the machine that owns its session when it is sent, not to whatever is in focus when it completes.
- One machine can be unreachable while the others keep working. Its sessions stay listed, the held transcript stays readable, and an action aimed at it is refused with the draft kept. The label alone does not stop the action; the refusal does.
- Clocks that disagree across machines reorder the list and make a revert cut the wrong rows, unless the shim supplies its own order.

## Not checked by me

- The other 14 cells of the Sol's 19 (delayed action with focus elsewhere, shared location, new session to a chosen machine, model favourites, global forms, the bad create rewrite).
- The Sol's source lines other than the five above.

## Limits

- Three made-up machines in one process on this Mac; no Router, no real second machine, no link, no real clock change.
- The registry that maps the client's ids to machines was held in memory; keeping it across a restart was not tested.
- Nine actions were routed (three prompts, three interrupts, three permission answers). Files, shells, version control and sign-in to providers were not.
- How the merged list is ordered across machines is a design question the test did not settle: it used a known order. The Sol suggests an order recorded by Central; that would give Central a new job and is not decided.
