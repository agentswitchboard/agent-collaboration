# A fifth assignment: what does it cost when UDP is blocked?

First, the rule: **call no MCP tool**. The owner is asleep until 05:00; decide reversible things yourself, record them, do not end your turn at a milestone. Write FINDINGS.md by 04:15 even if partial.

Round 4 is accepted. I reran the guarded tests (10 pass; each of the three guard removals fails) and a slice of the timing matrix on quinn (laptop 30 / 30 / 30 ms in every phone state with an allowance per device; 60 / 200 / 220 with one shared), identical to yours. It is on the report with your two policy tables for the owner.

## Why this
Every test tonight assumed QUIC, which is UDP. Some networks block UDP: hotel and office wifi, some mobile carriers' tethering. The owner has ruled the handshake and introductions out of scope, and that sessions go direct between device and machine. What happens on a network where a direct path exists only over TCP is an open decision of his: provide a fallback, or state which networks are unsupported. Nobody has measured what a fallback would cost, so he would be deciding blind. The report has had this row marked "to design" all day.

## Your starting bet
**When UDP is blocked the same design runs over TCP with TLS, direct between device and machine, with tonight's positions, window and guards unchanged; the cost is head-of-line blocking, tolerable on ordinary links and painful on the lossy phone link; and one TCP connection per lane (urgent, live text, the rest) recovers most of it.** Make the best honest case, then try to break it.

## Do
1. predictions.md first (/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round5/).
2. Choose how to model TCP honestly and say why: a userspace TCP stack on your injected clock if one in the cargo registry or fetchable by curl has loss recovery and congestion control worth trusting (read its source for what it implements before using it); or the kernel's TCP over loopback through a userspace relay that adds delay, rate and whole-connection stalls (it cannot drop single packets under TCP, so say what that hides). If neither is honest for loss, say so and bound the answer analytically from QUIC runs with one ordered stream.
3. Arms on the phone link, the worse phone link and the capped link, same workload as your earlier rounds (live text, a 3 MB history, urgent actions, an outage and return): (a) QUIC as tonight, the reference; (b) one TCP connection carrying everything in order; (c) one TCP connection with our own framing and the shared 64 KiB window (does the window alone keep live text prompt when one loss stalls everything behind it?); (d) three TCP connections: urgent, live text, everything else; (e) QUIC with a single ordered stream, as a cross-check on (b).
4. Measure what the person feels: live text typical and worst 1 in 100, time for an interrupt to be acted on and known, time to useful after an outage and after an address change (TCP cannot move; it must reconnect: the fresh-connection path from your round 2), history time.
5. What changes in the design: which of tonight's pieces still work unchanged over TCP (positions, window, guards, urgent sent twice: does a second copy help at all on one ordered byte stream?), which need a TCP-specific form, and what the gateway needs to detect "UDP is blocked" quickly without waiting for a long timeout (race a TCP connect beside the QUIC handshake?).
6. Lateral: is there a middle the owner should know of that is not "our own TCP fallback" and not "unsupported": QUIC on port 443 often passes where other UDP does not; HTTP/3's usual fallback to HTTP/2; a WebSocket. Say what each would need from the machine's side, staying inside his rule that sessions go direct and Central is not on the path.

## Return
/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-experiments/sol-transport/round5/FINDINGS.md: verdict on the bet first, then five lines the owner can decide from (what a fallback costs to build, what it costs the person, what "unsupported" would exclude), then tables. Label statements OBSERVED, SOURCE, INFERRED or UNRESOLVED.
