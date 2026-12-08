# Predictions before measurements

1. **INFERRED.** Established Quinn connections should retain the page and retransmit lost stream ranges after client address validation. I expect the severe low-rate path and cuts during loss recovery to stretch the tail, especially when the new path inherits an optimistic estimate.
2. **INFERRED.** I expect a counterexample before handshake confirmation or when the server's own address disappears. Client migration, address validation, and learning a new server destination are distinct mechanisms.
3. **INFERRED.** Successive moves and reversal will expose which state is keyed by peer address, which state belongs to the connection, and how quickly the spare connection IDs and path-validation traffic can be used. A fresh stream should only help after the connection has a viable route.
4. **INFERRED.** The patched quiche binary can settle only the schedules it actually implements. A comparison needs to identify forced cuts, page completion versus first live data, and whether the physical route can see the new peer address.
