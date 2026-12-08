# Predictions before the new runs

- **INFERRED.** Stock will reproduce the stall across the 12 port-change cells. Old-path re-probing can trigger validation failure but probably leaves loss accounting unchanged. CID retirement is the strongest public-call candidate, especially when the client retires the CID issued by the server. Original-stream success requires verified FIN with the old tuple blocked throughout.
- **INFERRED.** I expect no public path-abandon API on the release. Checked peer CID retirement and the public path timers may be as close as the caller can get.
- **INFERRED.** Requesting the missing suffix on a new stream should reconstruct the page in every cell. The request will replay at least the suffix and may duplicate bytes already buffered on the original stream.
- **INFERRED.** Marking outstanding packets lost when the sending path is released should unblock the stream if the release actually fires. Replaying at migration time could also work but would duplicate traffic during overlap.
- **INFERRED.** Quinn should recover across repeated cuts, burst loss, and reverse traffic. Cutting after its first Initial but before handshake confirmation has the best chance of failing. Require verified delivery on the same connection through the new port. Keep a page in flight at every repeated cut.

**OBSERVED.** Predictions precede the new runs. The times will come from the simulated transport clock. Host load and wall time will be recorded separately.
