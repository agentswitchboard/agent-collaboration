# Predictions recorded before the Lead's reading, source recheck, or runs

- **INFERRED.** Q1 should buffer far fewer bytes than unconstrained Quinn on the slow path, but background can consume the last shared writable bytes. I predict urgent-write refusal while the verified shared capacity is zero.
- **INFERRED.** With both streams continuously backlogged and an intermediate-priority stream eligible, quiche should select the promoted stream on the first eligible new STREAM emission after swapping priorities. Quinn can service the old high stream under its previous heap key and leave the promoted stream behind the intermediate stream. Count intervening bytes and elapsed time through the relay.
- **INFERRED.** A shared budget should improve urgent tails when admission is binding. Per-stream credit should limit monopolization, at a throughput cost if its round trip is long. A clean win requires Q1 or simple credit-based quiche to match or beat the Quinn single writer across profiles while delivering comparable bulk throughput.
- **INFERRED.** The writable snapshot should help choose existing streams. The worker likely needs explicit stream creation, an application wake and write-refusal handling. Migration and early data may have raw primitives with more limited worker support.
- **INFERRED.** A late ACK may contaminate RTT in either stack. The same stall requires the same packet schedule to produce both the late-ACK RTT rise and the recovery gap.
- **INFERRED.** quiche's alternating preference should hurt focused tails less under a datagram flood. With capped latest-state refresh I expect a smaller difference.
- **INFERRED.** Neither congestion controller wins every profile. Compare Cubic first and keep the two BBR versions separate.
