# Lead check: return Sol round 6 (the missing repaint on PageUp, and switching to a session shown from a held window)

Written 2026-12-05 00:40 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); driver and runs stay in `tmp/2026-12-04-experiments/sol-return/round6/`.

## What I reran myself

Nine cells in the real unchanged client with the Sol's driver (`bun .../round6/run.ts <cell> phone`, load about 18), all exit 0, outputs in lead-rerun/:

| Cell | My result | The Sol's |
| --- | --- | --- |
| Stock PageUp into a page not held | no fetched row appears; the next key shows it in 8 ms | same |
| The page fetched into the device's store before the key | still no fetched row from the first key; the next key 9 ms | same |
| End pressed while an older page is on its way, stock | the view jumps away from the bottom afterwards | same |
| The same with the plugin's guard | stays at the bottom | same |
| Switch to a held session whose history was reverted, 50 KiB held | labelled held view in 33 ms; current in 936 ms; nothing untrue shown | 32 to 47 ms; about 945 ms |
| Switch to a held session, unchanged | 33 ms; current in 321 ms | 48 / 317 |
| Switch to a held session with a turn running | 33 ms; current in 958 ms | 34 / 971 |
| Enter and Escape during the check, no guard | 2 actions reached the fixture against the old state | same |
| The same with the guard | 1 refused, 0 got through; current in 1,387 ms | same outcome |

Source I opened: `vendors/opencode/packages/tui/src/routes/session/index.tsx:465-478` (the client only asks for older history when the view is within one screen of the top of what is loaded, and then moves by the amount the key asked for) and `:932-938` (PageUp moves half a screen).

## Not rerun

The other 99 switch cases (108 in all), the three ways of forcing the fetched row to show, the two-process "prior visit" controls, the sizes on disk. The "current" times use injected delays, not a link.

## What it means

- The missing repaint is not a lost update. PageUp moves half a screen inside what was already loaded; the fetched page lands above the view. Forcing it into view moves the person further than the key asked.
- A held window makes a switch show a truthful, labelled view in about 30 to 90 ms in every case tried, including when the session had changed, been reverted, compacted, or the Router restarted.
- While the held view is being checked, actions must be refused: without that, Enter and Escape acted on an old state.
