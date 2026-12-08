# Hard address changes with a page in flight

**OBSERVED. The established control recovered. The copied pre-confirmation cut did not.** Both libraries finished the baseline port-move controls. In the copied Quinn stress arm, the old client address went away with the first server handshake flight in transit and none of 12 client associations became ready by 18 seconds. The corrected stress runs and source diagnosis are in progress.

| Case and link | Quinn finished, time, repeat bytes | Patched quiche finished, time, repeat bytes |
|---|---|---|
| control · capped | 6/6, 299–319 ms, 7110–132732 B | 6/6, 302–355 ms, 7008–9493 B |
| control · phone | 6/6, 1716–3180 ms, 6980–155445 B | 6/6, 2128–4625 ms, 8176–23478 B |
| repeat-copy · capped | 3/6, 10173–10173 ms, 132732–132732 B (3 fixture errors) | Arm unavailable |
| reverse-copy · capped | 3/6, 425–425 ms, 132732–132732 B (3 fixture errors) | Arm unavailable |
| handshake-copy · capped | 0/6, — ms, 0–0 B | Arm unavailable |
| repeat-copy · phone | 3/6, 11003–13927 ms, 135635–143979 B (3 fixture errors) | Arm unavailable |
| burst-copy · phone | 4/6, 1686–4096 ms, 13528–154032 B (2 fixture errors) | Arm unavailable |
| reverse-copy · phone | 3/6, 1999–2452 ms, 135650–152687 B (3 fixture errors) | Arm unavailable |
| handshake-copy · phone | 0/6, — ms, 0–0 B | Arm unavailable |
| handshake · capped | 0/6, — ms, 0–0 B | 0/6, — ms, 0–0 B |
| handshake · phone | 0/6, — ms, 0–0 B | 0/6, — ms, 0–0 B |
| first-initial · capped | 6/6, 305–386 ms, 0–0 B | 0/6, — ms, 0–0 B |
| first-initial · phone | 6/6, 1704–2927 ms, 1168–14767 B | 0/6, — ms, 0–0 B |
| server · capped | 0/6, — ms, 0–0 B | 0/6, — ms, 15126–15126 B |
| server · phone | 0/6, — ms, 0–0 B | 0/6, — ms, 8145–8145 B |
| ip-port · capped | 6/6, 317–320 ms, 7110–132732 B | 6/6, 302–355 ms, 7008–9493 B |
| ip-port · phone | 6/6, 1480–5418 ms, 6854–150944 B | 6/6, 2128–4556 ms, 8176–23478 B |
| slow · capped | 6/6, 1446–2502 ms, 34820–258381 B | 6/6, 1463–1832 ms, 7008–9494 B |
| slow · phone | 6/6, 6004–7960 ms, 26860–578235 B | 5/6, 6138–8750 ms, 13414–66790 B |
| walk-back · capped | 6/6, 5203–5222 ms, 46214–132732 B | 6/6, 5282–5336 ms, 43120–53768 B |
| walk-back · phone | 6/6, 6051–12951 ms, 35252–142826 B | 6/6, 6614–7494 ms, 25838–67759 B |
| repeat · capped | 6/6, 10186–10189 ms, 62598–132732 B | 0/6, — ms, 36152–38637 B |
| repeat · phone | 6/6, 10986–13927 ms, 53853–143979 B | 0/6, — ms, 32844–48072 B |
| burst · capped | 6/6, 1047–1111 ms, 20200–132732 B | 6/6, 1429–1731 ms, 22150–24629 B |
| burst · phone | 6/6, 1686–7587 ms, 13528–154032 B | 6/6, 3262–5674 ms, 12816–22244 B |
| reverse · capped | 6/6, 393–425 ms, 9442–132732 B | 6/6, 318–389 ms, 7008–9494 B |
| reverse · phone | 6/6, 1999–6135 ms, 7890–152687 B | 6/6, 1866–4024 ms, 8174–23458 B |
