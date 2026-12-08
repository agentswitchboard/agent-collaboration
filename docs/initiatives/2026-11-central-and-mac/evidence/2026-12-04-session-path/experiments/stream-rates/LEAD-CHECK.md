# Lead check: does the unchanged client stay quick while text streams at a real rate (return Sol, round 9)

Checked 2026-12-05 02:36 by the M3/M4 Lead. Findings in FINDINGS.md, every distribution in ACTION-DISTRIBUTIONS.md. Links into `native/runs/` point at the working folder `tmp/2026-12-04-experiments/sol-return/round9/`. My three reruns' receipts are in `lead-rerun/`.

## What I did myself

1. **Reran three cells in the real pinned client**, machine load about 4.

| Settled time, typical (worst), ms, 20 samples each | Nothing streaming (the Sol's) | 363 pieces a second, short text: the Sol's | mine | A single paragraph growing to 200 KB at 47 a second: the Sol's | mine |
|---|---|---|---|---|---|
| Type a character | 17 | 19 | 18 (25) | 29 | 21 (52) |
| Type 40 characters | 21 | 21 | 21 (22) | 39 | 42 (114) |
| PageUp | 13 | 14 | 13 (21) | 26 | 29 (57) |
| PageDown | 14 | 14 | 19 (21) | 31 | 35 (64) |
| End | 62 | 63 | 64 (67) | 86 | 92 (134) |
| Switch to a held session | 21 | 21 | 20 (28) | 21 | 41 (68) |
| Switch back to the streaming one | 27 | 33 | 32 (42) | 61 | 85 (176) |
| Command palette | 28 | 34 | 32 (42) | 57 | 54 (123) |
| Second Escape, to stopped | 49 | 56 | 54 (68) | one or two samples | 51 (one sample) |

2. **The stream's own cell** (363 a second, merged every 16 ms): mine delivered 2,904 pieces as 432 events (the Sol's 433), and the text on screen at the end equalled the source exactly.
3. **Opened three source places** at the pinned commit: `packages/client/src/solid/connection.ts:65-74` (the client itself queues incoming events and applies them every 10 ms); `packages/tui/src/app.tsx:1447` (the session view is keyed by session id, so switching away and back rebuilds it); `packages/tui/src/routes/session/message-parts.tsx:187-192` (the whole current text of a part is handed to the markdown renderer while it streams).

## What I accept

- At the two rates measured from real answers (47 and 363 pieces a second), with ordinary paragraph-shaped text, typing, scrolling held history and switching to a held session stayed within a few milliseconds of idle. The "device answers alone" result holds under a real stream.
- It does not hold for one very long unbroken paragraph: keys roughly doubled and the switch back tripled in my run, with single samples over 100 ms. The Sol traces that to the renderer re-reading the tail of a growing paragraph and to the view being rebuilt on a switch; I confirmed the two source places, not the profile.
- Merging pieces in the shim never changed the final text in the Sol's 28 comparisons, and a merge that is wrong shows up: a reversed batch had the same length and the wrong order.
- A fixed merge window adds delay when pieces are sparse and saves nothing; merging only what is already waiting does not.

## Not checked by me

- CPU and frame-rate figures; the 2,000-a-second burst; the phone-link clump cells; the part-boundary control; the 20-second sustained runs.

## Limits

- One Mac, a made-up session of 400 short rows held on the device, a test far side. The two real rates each come from one answer measured in November. No phone.
- Timings include the terminal driver's own send and capture, so differences of a few milliseconds are at the edge of what this can see.
