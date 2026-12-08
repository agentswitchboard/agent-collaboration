# Why quiche stalled on the in-flight page

**INFERRED. Verdict.** The bet holds when the phone can keep both addresses reachable. Raw quiche carried the original stream across a validated move in all 24 minimal runs with overlap. The composed journey’s immediate address cut exposes a separate quiche recovery limitation. When the old path loses its last flight, acknowledgements on the new path can leave the old path’s loss detection stuck. Quinn recovered that flight in all 24 minimal hard-cut runs. A phone can lose Wi-Fi before cellular is usable, so the report should keep the hard-cut result and add the overlap result.

**OBSERVED.** Cubic, seed 29, same IPv4 address with a new port. Values are **capped / phone**. Time starts at the address-change request. Continue means the first new-address packet that grows the ordered page prefix. Finish requires the same established connection, the same stream, all 137,000 validated bytes and a received FIN. Resent counts STREAM payload bytes emitted more than once after the request.

| Arm | Time to continue | Time to finish | Bytes resent |
|---|---:|---:|---:|
| quiche, original immediate cut | 165 / 934 ms | >18,000 / >18,000 ms | 2,336 / 10,636 B |
| quiche, immediate move with old address retained | 57 / 320 ms | 254 / 2,519 ms | 0 / 9,140 B |
| quiche, validate first and cut when the server moves | 256 / 1,083 ms | >18,000 / >18,000 ms | 2,332 / 3,498 B |
| quiche, validate first and retain the old address through drain | 150 / 1,083 ms | 275 / 1,481 ms | 0 / 1,166 B |
| Quinn, immediate cut | 112 / 637 ms | 303 / 2,279 ms | 12,798 / 15,504 B |

## Call sequence that worked

1. **SOURCE.** Keep the old socket reachable and bind the new one. Register the local source CIDs with the packet router, advertise spares with `new_scid` while `scids_left()` permits, and confirm each side has received an unused peer CID. The fixture advertised a limit of four and issued two additional IDs per peer. One established connection and the same stream ID are retained. [CID rules](tables/source.md)
2. **OBSERVED.** On the raw client, call `probe_path(new_local, machine_addr)`. Keep sending on the old active route and deliver packets for both address pairs with their original `RecvInfo`. Call `send()` and use each returned `SendInfo.from`, `.to` and `.at`, while driving the loss and idle timers. The client and server validated the candidate in the main minimal arm. [Candidate and commit traces](runs/diagnostics/validated-phone-cubic-29.log)
3. **OBSERVED.** Call `migrate_source(new_local)` on the client and send a fresh non-probing packet from the new address. The fixture used `send_ack_eliciting()` after candidate validation. The server selects the new tuple on a non-probing packet and reports `PeerMigrated` after server-side validation. In the follow-up composed runs, waiting for client-side validation before moving was sufficient in all six phone cases. The server still performed its own path handling. [Path events](tables/source.md) · [Client-validation follow-up](tables/composed-followup.json)
4. **OBSERVED.** Continue receiving old-address packets after the server has selected the new tuple. The minimal fixture kept that address reachable until it could verify the original page and FIN. Closing it at peer switch, even after both peers had validated the candidate, failed all 24 controls. **INFERRED.** Close a reachable old route only after the required old-flight data has drained. If it disappears first, use receiver progress and a bounded wait to decide when to request the missing range on a fresh stream or a new association. A path validation event alone does not establish that the ordered page is intact. [Minimal matrix](tables/migration-results.json)

## What broke at the hard cut

**SOURCE.** The composed harness changed only the phone’s port. For raw quiche it called `migrate_source`, immediately made the new port the only allowed receive address in the simulated cable, and requested a phone PING. For Quinn it changed the virtual socket address and called `local_address_changed`. Both carriers lost packets still addressed to the old port. The original quiche driver registered spare CIDs and used the addresses returned by `send()`. Explicitly draining each tuple with `send_on_path` also failed every hard-cut control. [Original driver and recovery source](tables/source.md)

**OBSERVED.** In the capped hard-cut cell, the old server path stayed at largest ACK **8** with **14,400 packet bytes** still in flight. PTO retransmitted old packet 9’s and 10’s STREAM ranges. The next missing byte, **7,009**, belonged to packet **11**. The new path reached ACK **127** and had no remaining packets in flight, while old packets **9–20** still occupied the old recovery ledger. The receiver had later offsets but its contiguous page stopped at **7,009 B**. Quiche used its new path and validated it server-side before the stall. [Path snapshots and emitted offsets](runs/diagnostics/original-capped-cubic-29.log)

**OBSERVED.** Allowing just one delayed original old-address packet through the capped control advanced the old largest ACK to **20**. The old flight drained and the same page finished at **304 ms**, with **13,200 B** of old-address packets still dropped. The phone BBRv2 version of that control advanced to ACK 20 and delivered more of the page, but still stopped with packets 21–23 outstanding on the old path. Across both address-change types, the one-packet control completed 18/24 cells. The six misses were BBRv2 on the phone profile. [Capped intervention](runs/matrix/port-cubic-capped-last-old-packet-29.log) · [BBRv2 tail control](runs/matrix/port-bbr-phone-last-old-packet-29.log)

**SOURCE.** In quiche the old path advances its loss frontier only on a newly acknowledged packet in that path’s sent ledger. The old-path switch callback performs ordinary loss detection, and old PTO takes a small set of the earliest outstanding packets without declaring them lost. Resending their STREAM ranges and acknowledging those ranges via other packets does not remove the original packets from that ledger. Quinn uses a packet-number-space frontier to find lost packets and requeue their STREAM ranges. Both libraries retain the logical stream. Quiche creates a fresh recovery object for the new tuple. Quinn clones RTT/congestion state for a same-IPv4-address port move and resets it for a different IP. In the capped witness, Quinn selected the new port at **16,356 B cwnd / 53.5 ms RTT** and the new IP at **12,000 B / 333 ms**. [ACK and congestion source](tables/source.md) · [Quinn port](runs/diagnostics/quinn-capped-cubic-29.log) · [Quinn IP](runs/matrix/ip-cubic-capped-quinn-29.log)

## Copied composed journey

**OBSERVED.** The copied fixture preserves the encrypted QUIC path, the partly staged 137,000 B page, the association and stream, the phone’s 2.5 s application hold, and the 18 s same-page check. Three seeds per controller and profile gave **0/12** original-page finishes after quiche’s hard cut, **10/12** with immediate overlap and **11/12** with validation plus overlap. One wait in the latter group let the page finish entirely on the old path. One immediate-overlap run ended with `InvalidState` before a complete migration receipt. Quinn BBR completed **6/6** hard cuts in this copied composed set. Quinn Cubic completed **4/6**, with two phone misses. [Composed matrix and outcomes](tables/migration-results.json)

**OBSERVED.** On seed 29, quiche completed the original page at **2,765 ms** on capped Cubic and **4,394 ms** on phone BBRv2 after validation and overlap. Both used the new route before completing. The composed app first read additional page bytes at +2,500 ms because of its deliberate hold. In a second set of 18 phone runs, immediate overlap, validation on both peers, and client-side validation each finished **6/6**, with the machine sending on the new route at finish. The earlier misses remain in the results. [Capped trace](runs/composed-matrix/validated-quiche-cubic-capped-29.trace) · [Phone trace](runs/composed-matrix/validated-quiche-bbr2-phone-29.trace) · [Second set](tables/composed-followup.json)

## What the device and machine integration would own

**INFERRED.** With raw quiche, the device needs socket ownership that can hold two addresses, receive and send on both, observe validation, initiate the switch, and retire the old route after the required data drains. The machine needs CID-based demultiplexing to the existing connection, correct source and destination metadata, and regular sends and timeouts on the live tuples. The shim needs an independent progress deadline and page-prefix recovery for an abrupt link loss. With Quinn, the device still detects the network change and creates its new socket. `Endpoint::rebind` updates the connection’s socket, CID rotation and path signaling, and the stack recovered old in-flight ranges in the minimal hard-cut tests. The stock tokio-quiche client worker fixes its local address when it is created and exposes no socket-rebind operation. Calling raw migration inside an application callback therefore leaves its I/O on the original address. [Exact API and I/O boundaries](tables/source.md)

**UNRESOLVED.** A physical phone may lose its old network before there is anything to drain. No on-device radio handoff or mobile build ran here. The result demonstrates raw QUIC, the phase in the copied journey and the difference between live overlap and a hard address cut. It leaves the product’s reconnect and re-request budget open.

## Three rerunnable cells

**OBSERVED.** From the repository root, the signed binaries ran these exact cells in **0.05 s**, **under 0.01 s**, and **0.01 s** of wall time. Read the final `result` line. `complete_ms=None` in the first cell is its retained expected timeout. The next two should finish the original stream.

```sh
r2=tmp/2026-12-04-experiments/sol-quiche/round2
"$r2/bin/migration-probe" original phone cubic 29
"$r2/bin/migration-probe" validated phone cubic 29
"$r2/bin/migration-probe" quinn phone cubic 29
```

**OBSERVED.** The full isolated matrix ran **168 cells** with zero command errors. It covers both link profiles, both controller families, three impairment seeds, port-only changes and changes of both IPv4 address and port. Raw logs, process exit codes and host load are beside the results. Migration times use the injected protocol clock. [Run method](tables/method.md) · [Binary identities](tables/binary-hashes.log) · [Predictions](predictions.md)
