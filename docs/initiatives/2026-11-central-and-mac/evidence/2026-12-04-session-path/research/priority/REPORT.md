# What goes first when a link comes up or comes back (lane: priority)

Saved by the Lead from the helper's messages of 4 December (helpers cannot write report files), condensed. Labels: O = seen in code, N = stated in the repository's own notes, I = the helper's inference. The Lead opened: Agent Studio `bridge-demand-models.ts:3-18`, `bridge-comm-worker-metadata-interest-order.ts:16-32`, `bridge-product-content-response-admission.ts:3`, `bridge-comm-worker-review-demand-ledger.ts:184-193`, the test at `…demand-ledger.unit.test.ts:318`; quinn `send_stream.rs:192-199, 211-220`, `streams/mod.rs:359-370`. All matched. The web survey (`rex-and-other-systems.txt`) was done by a second helper; the first re-checked most of its quotes in fetched copies and lists which it did not.

## Part 1 · Agent Studio's demand lanes
Repository `agentstudio`, commit `e3f4ba7ad2e02983efbfeb9b54fa5223e2abeae4`. Web paths under `BridgeWeb/src/core/`, Swift under `Sources/AgentStudio/Features/Bridge/`. Anchors: `agent-studio-anchors.txt`.

How it works (O unless marked):
- Two vocabularies: roles (selected, visible, nearby, speculative, background) and lanes (foreground, active, visible, nearby, speculative, idle). `models/bridge-demand-models.ts:3-18`.
- The view declares selection, viewport and hover; the worker derives membership (`comm-worker/bridge-comm-worker-reconciler.ts:28-119`) and orders it (`…review-demand-scheduling.ts:556-565`).
- To native go interests (review: selected and visible only, `…review-demand-scheduling.ts:507-523`) and `content.open`.
- Native keeps the latest interests per subscription (`Transport/BridgePaneProductContentDemandAuthority.swift:40-56`), resolves a request's lane once when it opens and never again (`Transport/BridgePaneProductSchemeProvider.swift:614-627`).
- Native admission has two effective classes: selected and visible admitted at once with no cap; background paced by a token bucket (burst 12, 1 a second after a 2 s cooldown). `Transport/BridgeContentDemandAdmission.swift:37-39, 175-214`; `Infrastructure/AppPolicies.swift:351-366`.
- Bounds: 3 reserved plus 9 dynamic review positions (`…demand-ledger.ts:212-218`); 12 concurrent content responses, first come first served (`…content-response-admission.ts:3, 30-80`); preparation pump in strict rank with aging after 8 bypasses (`…content-preparation-pump.ts:59-70, 268-308`).

Weaknesses:
- W1 (O). Three lane orderings disagree: web interest order puts "active" fourth, Swift file order second, Swift content order equal to foreground. Latent: production emits only foreground, visible, nearby.
- W2 (O, N). Four places decide order: ledger positions, pump rank, transport cap, native admission. The repository's cold review: "TS 'demand scheduler' is a staging buffer, not a scheduler" (`docs/wip/2026-07-04-cold-architecture-review-bridge-demand-system.md:83-85, 105`).
- W3 (O). The transport cap ignores priority: a visible request can queue behind background ones.
- W4 (O, effect I). Priority is lost on native: items not sent as interests resolve to "unspecified" and pass ungated; the lane is fixed at open.
- W5 (O, N). Stale work holds capacity. A record that left the view is skipped, not cancelled (`…demand-ledger.ts:191`); old-generation published work holds all 12 positions while new work waits, asserted by a test (`…demand-ledger.unit.test.ts:318-360`). The earlier spec required the opposite: "Rapid viewport changes cannot leave stale active records consuming capacity" (`docs/specs/bridge-viewer-transport/bridge-viewer-demand-optimization-gaps.md`, Gap 1).
- W6 (O, cost I). Every review content open waits for the latest interest commit at native (`…review-demand-scheduling.ts:231-250`).
- W7 (O). A demotion never takes effect in the pump: it only ever raises rank (`…content-preparation-pump.ts:233-266`).
- W8 (O). Dead mechanisms: a callback wired only in tests, policy constants with no users.
- W9 (N). Failures in the repository's notes: "fast scroll does not load all revealed files" through five fixes (`docs/wip/debugging/2026-07-04-bridge-scroll-loading-handoff.md`); "2408 background-interest loads in a few minutes while scrolling" (`AppPolicies.swift:356-362`); a "47-second urgent-command backlog" (`docs/wip/debugging/2026-08-24-bridge-comm-worker-backend-performance-investigation.md:233-235`); "spinning forever", "bridge fully frozen" (`docs/specs/2026-09-24-bridge-stability-redesign/2026-09-24-bridge-stability-requirements.md`).
- W10 (I). More states than the code handles: six lanes and five roles, two effective classes on native.
Never measured over a slow link: Agent Studio's path is local.

## Part 2 · Rex, standards and builders
- Rex: focus priority is advertised and, by a reply of its builder dated 11 November 2026 read through a mirror of the post, "isn't shipped yet. Its all in the mad science lab". Documented: a data ticket only for "each visible block in an attached session … At most 8 entries"; one data connection per block; a client more than 8 MiB of events behind is closed; "The authoritative terminal applies backpressure on the pty when all connected clients have a queue."
- RFC 9218 (HTTP/3 priorities): the receiver states urgency; "Expressing priority is only a suggestion"; §10.1 recommends "small amounts of bandwidth for all".
- Common pattern across RFC 9218, media over QUIC, Jitsi, LiveKit, Figma, VNC, RDP, MapLibre: the receiver says what it views and the sender schedules; a change reaches only work not yet handed to the transport, so transport buffers are kept small; out-of-view work is paused or cancelled, not only ranked lower; starvation is handled by a floor for every class. Chrome only raises a priority, never lowers it.
Details and quotes: `rex-and-other-systems.txt`.

## Part 3 · quinn 0.11.12 / quinn-proto 0.11.19 (O)
- Streams waiting to send sit in a heap ordered by priority then recency; one frame per pop (`streams/mod.rs:388-472`, `streams/state.rs:598-660`). Priority does not touch the congestion window, the pacer, packets in flight, or which blocked writer wakes.
- `set_priority` only assigns the field; a queued stream keeps its old place until it is next popped (`streams/mod.rs:359-370`, `state.rs:634-653`). Docs: "Changing the priority of a stream with pending data may only take effect after that data has been transmitted."
- `reset` by the sender drops buffered data and stops retransmission (`send_stream.rs:195-198`). `stop` by the receiver only tells the sender; queued bytes keep going out until the sending application resets (`state.rs:371-387, 630`).
- Datagrams: one first-come queue, written ahead of all stream frames, no order among them; when the buffer is full the oldest is dropped (`datagrams.rs:21-54, 154-162`; `connection/mod.rs:3350-3411`).

## Part 4 · Mechanisms available on our path (described, not recommended)
| Mechanism | Who states priority | Changes mid-flight | Queued work | Starvation |
|---|---|---|---|---|
| M1 the client declares its view, the machine orders sends | receiver | yes, per message | only unsent work is reordered | depends on M3 |
| M2 the library's stream priority | sender | when the stream is next popped | in-flight bytes unchanged | none: strict |
| M3 one application scheduler with a budget per class over a shallow transport buffer | sender, from receiver input | yes | what is already in the transport drains first | a floor or weights |
| M4 reset streams when the view changes | either asks, only the sender resets | yes | reset drops the buffer | not applicable |
| M5 status only for sessions not in view | receiver view, sender policy | yes | text is not produced or sent | not needed |
| M6 a separate connection for the focused thing | topology | only by moving work | per connection | fairness between connections |
| M7 datagrams for the focused session's live text | sender | per datagram | oldest dropped when full | datagrams starve streams |
| M8 pace or pull the background below the link rate | sender or receiver | yes | bounded by the pace | the low class still moves |
| M9 pause and resume a subscription | receiver | yes | production stops, the queue drains | not applicable |

## Not established
Whether Rex has shipped focus priority; what Rex sends for a block with no data connection; how Agent Studio's lanes behave on a slow link; why Agent Studio keeps old-generation positions; whether quinn orders retransmissions ahead of new data across priorities. Quotes taken from the second helper's notes only: Cloudflare's 16 KB, one LiveKit docs line, the Jitsi and Chrome figures.
