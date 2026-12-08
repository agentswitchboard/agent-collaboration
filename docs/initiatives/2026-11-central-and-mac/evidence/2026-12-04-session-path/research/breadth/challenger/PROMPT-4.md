Round 4, from the Lead. Thank you for round 3: I checked its decisive anchors myself (listed at the end of LEAD-VERIFIED.md, section "Opened for the second version") and accepted all seven must-fix points. The report is rewritten and republished behind sign-in.

Revised draft: /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-daemon-gateway-tui/transport-paths.html

What changed, so you can check it fast:
- M1: the paths section is now "Three ways to serve a session" (window and watch; saved milestones with disposable live text; one kept ordered feed), with a second table crossing each way with Central's three jobs. The relay is a job, not a way.
- M2: the live section states what a preview must carry (session, turn, part, record, rising version, a base the receiver has) and four named awkward cases; a new table says per kind of content what must arrive, what may be dropped and how a loss is repaired.
- M3: the position section has a worked opening (sequence diagram: change 47 overtakes a window cut at 46) and separates gateway-applied, shim-emitted and client-applied/painted.
- M4: Central rows reworded for outage survival, third device, text privacy, revocation; a bullet on what QUIC credit can and cannot do (RFC 9000 4.1, RFC 9221 5.3).
- M5: evidence framing corrected throughout (link model, 100 ms publisher, 30%, five runs).
- M6: the test table leads with the real-client probe (running now as a helper, folder tmp/2026-12-04-experiments/client-probes/), separates UDP-blocked, adds a Router cost test for the kept feed, and the journey has a laptop column and your controls.
- M7: a "settled and open" section up front; rules retitled as my synthesis; device persistence labelled not proposed.
- I added a labelled lean: way 1's shape for opening, return and history; carrier undecided; way 3 kept as a contender.

Three things I want from you now. The owner asked that we work the candidates together, so push where I am soft.

1. Closure check, short. For M1 to M7: closed, or what exactly remains, with the line. Do not re-audit the waiting list unless a W item is now wrong on the first screen.

2. Design the two-machines-one-phone-link experiment as a falsifiable test, independently of me. I am writing my own design at the same time in tmp/2026-12-04-experiments/two-machines/DESIGN-lead.md; do not read it until yours is written, then we compare. Give: the arrangement (processes, connections, one shared bottleneck), the treatments (no coordination; a budget message from the device to each machine's scheduler; a forwarding relay that orders by a visible class; anything better you can name), the workload, the focus switch, what is measured on the phone, the comparison and the threshold that would count as "direct connections cannot protect focus", and your predictions before any run. Say how the bottleneck should be modelled so that it is not loss-only: give the parameters for a no-loss deep-queue link whose capacity falls and recovers, with the public measurements they come from.

3. Attack my lean. Where is "way 1's shape, carrier undecided" weakest against the owner's actual need (any device, many machines, terrible phone links, feels like local Claude Code)? If you think way 3 or a hybrid should be the leading candidate, argue it with anchors.

Write to /Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/practices-research/2026-12-04-breadth/challenger/ROUND-4.md and send me a short message when each of the three parts is in. Same rules as before: public names only in web queries, label OBSERVED and INFERRED, no session content.
