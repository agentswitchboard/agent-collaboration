## A: lateness per byte (ms), seconds >250 ms behind, recovery after outage (ms)
| link | cell | ok | median | p99 | max | s>250 | recovery | backlog at return B | first adv after return ms | load |
|---|---|---|---|---|---|---|---|---|---|---|
| phone | A1-FAST-R128 | 5/5 | 176 (175..179) | 209 (206..216) | 231 (228..335) | 0.00 (0.00..0.08) | none 5/5 | none 5/5 | none 5/5 | 26..64 |

## A: bytes and sources (per run totals; dg = QUIC datagram payload incl. our 10-byte header; stream = live text handed to the stream)
| link | cell | dg down n | dg down KB | dg arrived n | dg QUIC frames tx | acks up n | acks up KB | acks heard | stream live KB | relay down loss/queue/blackout pkts | relay up loss/queue | wire down KB | wire up KB | first by dg % | prefix adv by dg % | dg bytes new % |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| phone | A1-FAST-R128 | 1498 (1490..1513) | 206 (205..209) | 1421 (1406..1442) | 1498 (1490..1513) | 0 | 0 | 0 | 51 (51..51) | 596 (508..633) / 0 / 0 | 204 (172..288) / 0 | 690 (618..700) | 187 (172..194) | 72.3 (71.0..75.5) | 72.3 (71.0..75.5) | 20.3 (19.7..21.0) |

## A outages: QUIC datagram buffer and datagram arrivals after return
| link | cell | outage s | dg sent during outage | max bytes queued in QUIC dg buffer | dg arrivals in 2 s after return | new bytes they carried |
|---|---|---|---|---|---|---|

## A BURSTY: burst completion (ms; per run median and max over its bursts) and FAST-bytes-only lateness
| link | cell | burst med | burst max | fast-only median | fast-only p99 | fast-only s>250 |
|---|---|---|---|---|---|---|

## B: window in view
| link | cell | ok | waits>100 of pages | med wait>100 | worst wait | scroll s (ideal) | return to live ms | behind at jump B | behind at jump s | tail-before med/p99 | after-return med/p99 | away med/p99 | load |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|

| link | cell | stream KB live/status/requested/nearby | dg down n / tail n | relay queue drops down/up | relay loss down | jump msg -> machine ms | demand tx/rx |
|---|---|---|---|---|---|---|---|

runs: 5, failed or not ok: 0 []