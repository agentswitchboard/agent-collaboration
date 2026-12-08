# An eighth assignment: try to break quinn on a hard address change

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 03:45 even if partial, writing each row as it completes.

Round 7 is accepted. I reran eight cells and recomputed the headline medians from your 640 rows (5,235 / 6,405 ms with the 5 s trigger; 230 / 1,270 ms started at once; one effect per action; zero bytes sent twice; 32 of 32 late replies refused; nothing to a wrong identity). It is on the report with your advice to stay on TCP and the return cliff stated plainly.

## Why this
The library question now turns on one comparison. When a phone's old address vanishes at once with a page in flight, quiche 0.30.1 never finishes the page on that connection; quinn 0.11.12 always did in the cells run (24 of 24, and the ten I reran). quiche can be made to match with a 43-line patch from the project's own open fix. So "quinn handles a hard cut by itself" is quinn's clearest advantage, and it rests on one kind of hard cut. Nobody has tried to break it. Two other Sol sessions were given this and could not hold a turn. The fixture is at /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-quiche/round2/ (code/, bin/migration-probe; arms and source reading in tables/source.md) and a copy with more arms at /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-quiche-b/ (code/, run-matrix.sh). Copy what you need into /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round8/; do not edit their files.

## Your starting bet
**quinn recovers a page in flight across any hard address change the fixture can produce: it never needs the application to ask for the data again.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round8/).
2. In that fixture, quinn with Cubic and with BBR, capped and phone links, seeds 29, 83, 181, a 137 KB page in flight, each of: (a) three hard cuts five seconds apart; (b) a hard cut in the middle of a loss burst; (c) a hard cut while a second stream is sending the other way; (d) a hard cut just after a new connection's first packet, before the handshake is confirmed; (e) a hard cut where the new address has a tenth of the old one's rate; (f) a hard cut followed by the old address coming back while the new one dies (the phone walks back into Wi-Fi); (g) both the address and the port changing, and the machine's side changing instead of the phone's.
3. For each: does the page finish on the same connection, how long from the cut, how many bytes sent again, and what the connection's send allowance and round-trip estimate were just after (does it start slow or carry the old values to the new path).
4. If any case does not finish: the exact cell, what quinn was waiting for (from its own state), and whether the fresh-stream request that rescued quiche rescues it.
5. The same cases on quiche with the patch binary at /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-quiche-b/bin/migration-patched, as far as its arms allow, so the two are side by side.
6. Read in quinn's source what it does on `local_address_changed` or a rebind to data in flight and to its congestion state, with file and line, so the result has a reason.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round8/FINDINGS.md: verdict on the bet first, then one table (case by link: finished of N, time, bytes sent again, for quinn and for patched quiche), then any failing cell in full. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED. Give the exact command for three cells I can rerun in under a minute each.
