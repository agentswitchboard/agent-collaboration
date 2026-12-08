# Predictions before measurements

- INFERRED — A one-second timer after End will sometimes fire on the worse phone while a healthy association is still finishing an in-order prefix or coming out of a fade. Short-lived false candidates should preserve correctness yet still spend packets, stream/connection room, or latency.
- INFERRED — A timer that resets only on validated, contiguous movement toward the focused target will beat a timer that resets on arbitrary received traffic. A transport ACK for End can rule out some causes without establishing that the view is current.
- INFERRED — A floor plus measured arrival gaps or RTT should avoid some false repairs. Long fades and outlier-driven estimates can still make recovery slow. An immediate race will likely win the fastest actual failures and spend the most on healthy cases.
- INFERRED — A second repair trigger during an active incident should coalesce. A bounded candidate and a single fenced commit matter more to correctness than the timing rule.
- INFERRED — “Catching up” is an honest early state once End is accepted and the local view has yet to meet its target. “Stale” needs an explicit no-freshness boundary. Neither label alone should trigger an action retry.
