# Lead check: quiche Sol round 2 (why quiche did not carry a page across an address change)

Written 2026-12-05 00:37 EST by the Lead. The Sol's report is [FINDINGS.md](FINDINGS.md); code, binaries and all 168 cells stay in `tmp/2026-12-04-experiments/sol-quiche/round2/`.

## What I reran myself

`bin/migration-probe <arm> <link> <controller> 29`, ten cells, all exit 0 (simulated clock; one stream sending a 137,000-byte page; the phone's port changes part way). Milliseconds from the change:

| Arm | Link, controller | Page continues | Page finishes | Same as the Sol's |
| --- | --- | --- | --- | --- |
| quiche, old address gone at once | capped, Cubic | 165 | **never** | yes |
| quiche, old address gone at once | phone, Cubic | 934 | **never** | yes |
| quiche, old address gone at once | phone, BBR v2 | 952 | **never** | (not in its short table) |
| quiche, new path checked first, old address cut when the machine switches | phone, Cubic | 1,083 | **never** | yes |
| quiche, move at once, old address kept reachable | phone, Cubic | 320 | 2,519 | yes |
| quiche, new path checked first, old address kept until drained | capped, Cubic | 150 | 275 | yes |
| quiche, new path checked first, old address kept until drained | phone, Cubic | 1,083 | 1,481 | yes |
| quinn, old address gone at once | capped, Cubic | 112 | 303 | yes |
| quinn, old address gone at once | phone, Cubic | 637 | 2,279 | yes |
| quinn, old address gone at once | phone, BBR | 701 | 1,737 | (not in its short table) |

## Not rerun, not opened

- The other 158 cells, the composed-journey copies (0 of 12, 10 of 12, 11 of 12, then 6 of 6 three ways), and the one-packet control.
- The explanation of why (quiche's old path only advances its loss detection on a packet newly acknowledged on that path, so packets stranded on a vanished address are never declared lost, where quinn finds them by packet number) is the Sol's reading of both libraries' source. I did not open those lines.

## What it means

- It is the library, not the test harness, when the old address disappears at once. That is the ordinary case on a phone: Wi-Fi goes before cellular is ready.
- quiche carries the stream fine if both addresses stay reachable through the move. That needs our code to hold two sockets and decide when to let the old one go; quinn does the hard-cut case itself.
- With quiche, the hard cut needs the page recovered another way (the replacement connection the composed journey already used).
