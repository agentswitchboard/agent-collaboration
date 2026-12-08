# A seventh assignment: does it hold for content that looks like real sessions?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:15 even if partial.

Round 6 is accepted. I ran your one command on both versions myself: the pinned client 22 of 22, the newest upstream client 17 pass, 4 fail, 1 review. It is on the report as "Does 'client unchanged' survive a client update", and I have decided (a reversible call of mine) that "unchanged" means pinned and upgraded behind your gate.

The challenger audited the night's summary (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/challenger/ROUND-8.md, "What is still unexplored", point 5). Nearly every test tonight used short ASCII rows. Real agent sessions are not like that: one tool result can be megabytes; text is multi-byte; there are diffs, images, forms, and long reasoning blocks that stream for minutes.

## Your starting bet
**The shim's guarantees and the fence hold unchanged for realistic content: a multi-megabyte tool output, multi-byte text split anywhere, a long streaming block crossing several page reads, large diffs and attachments; and the unchanged client stays responsive while they arrive.** Make the best honest case, then try to break it.

## Do (made-up content with realistic shapes; never real session text)
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round7/).
2. Read the client source for what it does with a very large part (truncation, virtualised rendering, a size limit, a collapsed view), for how text deltas are joined (bytes or code points; what happens to a delta that ends mid-character or mid-grapheme, or inside a markdown fence or an ANSI sequence), and for attachments and diffs. File and line.
3. Through your fence and device-store shim, data tier then native: (a) a 2 MB tool output arriving as one page, and as a stream of deltas; (b) text with multi-byte characters and combined emoji, with every delta boundary placed to cut a character; (c) one reasoning block streaming for five minutes at a realistic rate while the person pages up and down ten times; (d) a 500-line diff and a 1 MB attachment reference; (e) twenty tool calls starting and finishing within one second; (f) a session of 5,000 rows opened cold. For each: exact-screen or exact-store oracle, time the client's event loop was blocked (your forced-turn technique in reverse: measure it), memory, and whether the fence's hold stayed in milliseconds.
4. The wire side says items may arrive in staged pieces within a 64 KiB budget. What can the shim show the client for an item that is only partly on the device: nothing, a placeholder row, a growing row? Test what the client does with each, including when the rest never arrives.
5. Add what you find to your one-command gate as new checks, and run them on the newest upstream client too.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-client/round7/FINDINGS.md: verdict on the bet first, then what breaks and at what size, then the new gate rows. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
