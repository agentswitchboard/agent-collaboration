# A fifth assignment: the copy a device holds, when the device is offline or access is withdrawn

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:00 even if partial, writing each result as it completes. Use made-up content only.

Rounds 2 to 4 are accepted and on the report (the crash cases, what can be known about an action, and that sending early does not make saving first free).

## Why this
The night's biggest improvement to how remote feels is holding more on the device: a held window makes a switch 33 ms instead of 2.5 s, and reopening with no network works at all only because of it. That has a cost nobody has looked at. The owner will be asked what a held copy may show when the device is offline, and what happens to it when access is taken away. Before he is asked he needs to know what can actually be promised and what each promise costs. Do not design sign-in or the handshake (the owner has ruled that out of scope): assume the device and machine already have an authenticated connection when they are connected, and look only at the held copy.

## Your starting bet
**A device's held copy can be made unreadable within a bounded, chosen time after access is withdrawn, even if the device never connects again, and doing so adds no wait a person would notice to reopening with no network or to switching to a held session.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/round5/).
2. State the promises that are possible in principle and the ones that are not, in plain words, each with its reason: for example a copy already read by a person cannot be unread; a device that is offline cannot hear a withdrawal; a clock on the device can be set back.
3. Build the smallest real version in your own folder, with a SQLite store of the same shape tonight's tests used: the held copy sealed under a key the device holds only for a limited time (a lease renewed while connected), per session or per machine. Measure on this Mac: reopening with no network (seal on and off), switching to a held session, writing live pages into the store, renewing; typical, slow one in a hundred, worst, with machine load beside them.
4. The cases, each as a test with a failing control: lease expires while offline (what the person sees, and what is still on disk); access withdrawn while connected (how fast the copy stops being readable, and what a view already on screen does); withdrawn while offline, device comes back; the device's clock set back; the process killed mid-renewal; two sessions on two machines with different leases; the app's own search or scrollback over an expired copy.
5. What a lease length trades: for 5 minutes, an hour, a day, a week, how long a withdrawn device can still read, against how long a person on a plane can still read their own session. One table.
6. What the platform gives or takes: say from sources what a macOS app and an iPhone app can rely on for keeping a key from being copied off the device, and what a terminal program cannot. SOURCE claims need the document or file and line.
7. What this means for the shim and the unchanged client: where the sealed store sits, what the client is handed when the copy is expired (the stale and read-only labels tonight's client rounds built, or nothing), and whether anything of the session stays in the client's own memory or files outside our store.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/record/round5/FINDINGS.md: verdict on the bet first, then one table (the promise, possible or not, what it costs, measured), then the lease-length table, then what stays outside our control. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
