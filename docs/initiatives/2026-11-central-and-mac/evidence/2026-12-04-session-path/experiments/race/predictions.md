# Predictions before new measurements

1. INFERRED. A cold fresh connection wins against the 9.8 s Quinn stall, but loses against sub-RTT recovery on shorter or lossier schedules. Real 0-RTT reduces the handshake cost when a ticket is already held. Rejected early data must fall back to one replay-safe request.
2. INFERRED. An ordinary application ping remains congestion-controlled on the old path. Rebinding the same local address leaves the ACK-derived timer in play; validated address migration may change the result. None of these is inherently an application-attachment barrier.
3. INFERRED. A single fresh attempt still shares the same access queue and can be refused by a per-device admission limit. Separate winner generation, action idempotency, and version coverage checks are all necessary. Removing any of them should let a late or repeated event corrupt state.
