# Multi-device measurement receipts


## Laptop timing, independent routes

| Engine | Phone route | Phone scenario | Admission | Runs | Paired vectors equal to solo | Per-run p50 range (ms) | Per-run p99 range (ms) | Max range (ms) | Revisions per run |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn | phone | alone | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | phone | healthy | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | phone | reader-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | phone | wire-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | phone | history | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | phone | reconnect | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | phone | reader-stall | shared-live | 12 | 0 | 60 | 120–200 | 200–220 | 1300 |
| quinn | deep | alone | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | deep | healthy | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | deep | reader-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | deep | wire-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | deep | history | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | deep | reconnect | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quinn | deep | reader-stall | shared-live | 12 | 0 | 70–80 | 120–220 | 200–220 | 1300 |
| quiche | phone | alone | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | phone | healthy | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | phone | reader-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | phone | wire-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | phone | history | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | phone | reconnect | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | phone | reader-stall | shared-live | 12 | 0 | 60 | 120–200 | 120–220 | 1300 |
| quiche | deep | alone | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | deep | healthy | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | deep | reader-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | deep | wire-stall | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | deep | history | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | deep | reconnect | per-device | 12 | 12 | 30 | 30 | 30 | 1300 |
| quiche | deep | reader-stall | shared-live | 12 | 0 | 55–70 | 120–200 | 200–220 | 1300 |

OBSERVED. 240 non-solo per-device runs each matched all 1,300 solo latencies.

## Shared physical egress, per-device app allowances kept

| Engine | Phone route | Phone scenario | Runs | Laptop p99 (ms) | Laptop max (ms) |
| --- | --- | --- | --- | --- | --- |
| quinn | phone | alone | 3 | 45 | 45 |
| quinn | phone | healthy | 3 | 90–95 | 100–135 |
| quinn | phone | reader-stall | 3 | 85–145 | 100–200 |
| quinn | phone | history | 3 | 140–155 | 170–200 |
| quinn | deep | alone | 3 | 45 | 45 |
| quinn | deep | healthy | 3 | 90–95 | 105–110 |
| quinn | deep | reader-stall | 3 | 80–120 | 115–200 |
| quinn | deep | history | 3 | 205–355 | 265–415 |
| quiche | phone | alone | 3 | 45 | 45 |
| quiche | phone | healthy | 3 | 65 | 75–90 |
| quiche | phone | reader-stall | 3 | 90–105 | 135–165 |
| quiche | phone | history | 3 | 150–240 | 165–270 |
| quiche | deep | alone | 3 | 45 | 45 |
| quiche | deep | healthy | 3 | 70–75 | 90–115 |
| quiche | deep | reader-stall | 3 | 75–100 | 90–140 |
| quiche | deep | history | 3 | 205–445 | 275–505 |

## Phone retained bytes and catch-up

| Engine | Link | Stall | Policy | Runs | Peak app-owned B | Peak app + unconfirmed B | Live covers restore cut (ms) | Facts cover restore cut (ms) | P archive done from request (ms) | Fresh windows requested | Full durable replay at stop |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn | phone | reader-stall | queue-all | 5 | 522664 | 531736 | 16310 (4 censored) | 1000–1440 | — | 0 | 5 |
| quinn | phone | wire-stall | queue-all | 5 | 719952 | 736336 | — (5 censored) | 8575–10685 (3 censored) | — | 0 | 2 |
| quinn | phone | history-stall | queue-all | 5 | 3460892 | 3505948 | 18180–24105 | 765–1420 | 81755–104825 | 0 | 5 |
| quinn | phone | reader-stall | cursor-latest | 5 | 1800 | 18184 | 945–1365 | 945–1365 | — | 0 | 5 |
| quinn | phone | wire-stall | cursor-latest | 5 | 1800 | 18184 | 13115–14945 (3 censored) | 10615–13470 (3 censored) | — | 0 | 2 |
| quinn | phone | history-stall | cursor-latest | 5 | 3880 | 48936 | 655–1370 | 655–1345 | 71165–88970 | 0 | 5 |
| quinn | phone | reader-stall | fresh-window | 5 | 1800 | 18212 | 735–1405 | 735–1405 | — | 2–4 | 5 |
| quinn | phone | wire-stall | fresh-window | 5 | 1800 | 18212 | — (5 censored) | — (5 censored) | — | 1–2 | 0 |
| quinn | phone | history-stall | fresh-window | 5 | 3880 | 48964 | 655–1255 | 655–1000 | 64365–97685 | 2–3 | 5 |
| quinn | deep | reader-stall | queue-all | 5 | 717568 | 727080 | — (5 censored) | 1345–5385 | — | 0 | 5 |
| quinn | deep | wire-stall | queue-all | 5 | 494728 | 511112 | — (5 censored) | — (5 censored) | — | 0 | 0 |
| quinn | deep | history-stall | queue-all | 5 | 3752892 | 3792396 | 42585–59205 | 1525–6530 | 163560–212315 | 0 | 5 |
| quinn | deep | reader-stall | cursor-latest | 5 | 1800 | 18184 | 2085–5300 | 1980–5280 | — | 0 | 5 |
| quinn | deep | wire-stall | cursor-latest | 5 | 1800 | 18184 | — (5 censored) | — (5 censored) | — | 0 | 0 |
| quinn | deep | history-stall | cursor-latest | 5 | 3880 | 48936 | 1975–3870 | 1975–3865 | 160700–179765 | 0 | 5 |
| quinn | deep | reader-stall | fresh-window | 5 | 1800 | 18212 | 2595–7880 | 2070–7880 | — | 4–8 | 5 |
| quinn | deep | wire-stall | fresh-window | 5 | 1800 | 18212 | — (5 censored) | — (5 censored) | — | 1–2 | 0 |
| quinn | deep | history-stall | fresh-window | 5 | 3880 | 48964 | 2115–5150 | 1355–5150 | 142755–171725 | 5–8 | 5 |
| quiche | phone | reader-stall | queue-all | 5 | 509692 | 517952 | — (5 censored) | 945–1225 | — | 0 | 5 |
| quiche | phone | wire-stall | queue-all | 5 | 684136 | 696758 | — (5 censored) | 9940 (4 censored) | — | 0 | 1 |
| quiche | phone | history-stall | queue-all | 5 | 3463176 | 3495404 | 18095–22815 | 1000–1590 | 73510–99455 | 0 | 5 |
| quiche | phone | reader-stall | cursor-latest | 5 | 1800 | 18184 | 1030–1590 | 730–1515 | — | 0 | 5 |
| quiche | phone | wire-stall | cursor-latest | 5 | 1800 | 18184 | 2430 (4 censored) | 2115 (4 censored) | — | 0 | 1 |
| quiche | phone | history-stall | cursor-latest | 5 | 3880 | 48936 | 850–1200 | 850–1045 | 72440–99885 | 0 | 5 |
| quiche | phone | reader-stall | fresh-window | 5 | 2372 | 18212 | 750–1395 | 735–1395 | — | 2 | 5 |
| quiche | phone | wire-stall | fresh-window | 5 | 1828 | 14036 | 2475 (4 censored) | 2225 (4 censored) | — | 1–2 | 1 |
| quiche | phone | history-stall | fresh-window | 5 | 3908 | 48964 | 1740–11965 | 1035–1365 | 74135–91895 | 2–3 | 5 |
| quiche | deep | reader-stall | queue-all | 5 | 712492 | 722444 | — (5 censored) | 2000–5245 | — | 0 | 5 |
| quiche | deep | wire-stall | queue-all | 5 | 748996 | 765000 | — (5 censored) | 3225–10470 (2 censored) | — | 0 | 3 |
| quiche | deep | history-stall | queue-all | 5 | 3730912 | 3766772 | 42460–52685 | 1485–3465 | 149030–199410 | 0 | 5 |
| quiche | deep | reader-stall | cursor-latest | 5 | 1800 | 18184 | 1990–5930 | 1925–5235 | — | 0 | 5 |
| quiche | deep | wire-stall | cursor-latest | 5 | 1800 | 18184 | 3530–14850 (2 censored) | 2805–10210 (2 censored) | — | 0 | 3 |
| quiche | deep | history-stall | cursor-latest | 5 | 3880 | 48936 | 2510–6980 | 1915–6905 | 150220–193260 | 0 | 5 |
| quiche | deep | reader-stall | fresh-window | 5 | 2372 | 18756 | 2140–8700 | 2015–6770 | — | 4–8 | 5 |
| quiche | deep | wire-stall | fresh-window | 5 | 2372 | 18212 | 3370–11300 (2 censored) | 2850–9265 (2 censored) | — | 2–5 | 3 |
| quiche | deep | history-stall | fresh-window | 5 | 3908 | 48964 | 2840–18465 | 1970–3935 | 144305–182605 | 1–7 | 5 |

## History-stall memory over time, seed 1

| Engine | Link | Policy | 7 s KiB | 9 s KiB | 12 s KiB | 18 s KiB | 19 s KiB | 24 s KiB | 30 s KiB | 60 s KiB | 180 s KiB | 260 s KiB |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn | phone | queue-all | 50.9 | 3107.0 | 3205.3 | 3396.1 | 3384.3 | 3194.4 | 2956.5 | 1806.2 | 74.3 | 74.3 |
| quinn | phone | cursor-latest | 11.9 | 41.1 | 47.8 | 47.8 | 47.8 | 33.6 | 36.6 | 30.8 | 0.8 | 0.8 |
| quinn | phone | fresh-window | 11.9 | 41.5 | 47.8 | 47.8 | 40.1 | 41.9 | 39.6 | 30.8 | 0.8 | 0.8 |
| quinn | deep | queue-all | 76.9 | 3154.4 | 3249.9 | 3441.3 | 3426.1 | 3563.3 | 3700.2 | 3016.4 | 664.2 | 98.3 |
| quinn | deep | cursor-latest | 11.0 | 44.1 | 47.8 | 47.8 | 45.2 | 47.8 | 41.9 | 30.8 | 0.8 | 0.8 |
| quinn | deep | fresh-window | 3.1 | 43.7 | 47.8 | 47.8 | 40.1 | 39.2 | 33.8 | 30.8 | 0.8 | 0.8 |
| quiche | phone | queue-all | 59.2 | 3100.7 | 3197.8 | 3388.5 | 3375.0 | 3169.6 | 2952.4 | 1914.0 | 74.3 | 74.3 |
| quiche | phone | cursor-latest | 11.0 | 18.7 | 47.8 | 47.8 | 15.2 | 21.6 | 27.1 | 26.2 | 0.8 | 0.8 |
| quiche | phone | fresh-window | 11.0 | 24.8 | 47.8 | 47.8 | 12.4 | 15.5 | 37.7 | 20.2 | 0.8 | 0.8 |
| quiche | deep | queue-all | 78.6 | 3154.5 | 3250.0 | 3441.4 | 3427.0 | 3550.4 | 3676.3 | 2821.1 | 98.3 | 98.3 |
| quiche | deep | cursor-latest | 10.5 | 30.9 | 47.8 | 47.8 | 12.9 | 38.7 | 34.4 | 15.6 | 0.8 | 0.8 |
| quiche | deep | fresh-window | 3.3 | 31.5 | 47.8 | 47.8 | 12.9 | 35.2 | 29.2 | 29.7 | 0.8 | 0.8 |

## Ordered facts and direct responses

| Engine | Phone link | Scenario | Policy | Alternate order | Router numbered decisions | Laptop direct replies | Phone direct replies | Effects L/P/X |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn | phone | parallel-actions | - | no | #15 Laptop PromptQueued(1) at 6250; #16 Phone Interrupted(7) at 6350 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 8550 | 1/1/0 |
| quinn | phone | actions-reconnect | - | no | #15 Laptop PromptQueued(1) at 6250; #16 Phone Interrupted(7) at 6380 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 19495 | 1/1/0 |
| quinn | phone | watch-only | - | no | #15 Laptop PromptQueued(1) at 6250 | 42 PromptQueued(1) at 6280 | 41 ControlDenied at 6485 | 1/0/0 |
| quinn | phone | permission | first-valid | no | #15 Laptop AnswerApplied(true) at 6230; #16 Phone AlreadyAnswered(true,Laptop) at 6395 | 51 AnswerApplied(true) at 6260; AnswerApplied(true) at 8360 | 52 AlreadyAnswered(true,Laptop) at 7045; AlreadyAnswered(true,Laptop) at 8805 | 1/0/0 |
| quinn | phone | permission | first-valid | yes | #15 Phone AnswerApplied(false) at 6395; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 7045; AnswerApplied(false) at 8710 | 0/1/0 |
| quinn | phone | permission | phone-resolver | no | #15 Laptop ResolverRequired(Phone) at 6230; #16 Phone AnswerApplied(false) at 6395 | 51 ResolverRequired(Phone) at 6260; ResolverRequired(Phone) at 8360 | 52 AnswerApplied(false) at 7045; AnswerApplied(false) at 8800 | 0/1/0 |
| quinn | phone | permission | phone-resolver | yes | #15 Phone AnswerApplied(false) at 6395; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 7045; AnswerApplied(false) at 8710 | 0/1/0 |
| quinn | phone | permission | hold-conflict | no | #15 Laptop VotePending at 6230; #16 Phone ConflictHeld at 6395 | 51 VotePending at 6260; VotePending at 8360 | 52 ConflictHeld at 7045; ConflictHeld at 8800 | 0/0/0 |
| quinn | phone | permission | hold-conflict | yes | #15 Phone VotePending at 6395; #20 Laptop ConflictHeld at 7070 | 51 ConflictHeld at 7100; ConflictHeld at 8360 | 52 VotePending at 7045; VotePending at 8710 | 0/0/0 |
| quinn | phone | revert | reject-stale | no | #15 Laptop Reverted(2,3) at 6290; #16 Phone StaleHead(1,2) at 6350 | 61 Reverted(2,3) at 6320 | 62 StaleHead(1,2) at 6485; StaleHead(1,2) at 8750 | 1/0/0 |
| quinn | phone | revert | reject-stale | yes | #15 Phone PromptQueued(1) at 6350; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6475; PromptQueued(1) at 8870 | 1/1/0 |
| quinn | phone | revert | append-at-new-head | no | #15 Laptop Reverted(2,3) at 6290; #16 Phone PromptQueued(2) at 6350 | 61 Reverted(2,3) at 6320 | 62 PromptQueued(2) at 6485; PromptQueued(2) at 8750 | 1/1/0 |
| quinn | phone | revert | append-at-new-head | yes | #15 Phone PromptQueued(1) at 6350; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6475; PromptQueued(1) at 8870 | 1/1/0 |
| quinn | phone | revert | confirm-new-head | no | #15 Laptop Reverted(2,3) at 6290; #16 Phone ConfirmHead(1,2) at 6350 | 61 Reverted(2,3) at 6320 | 62 ConfirmHead(1,2) at 6485; ConfirmHead(1,2) at 8750 | 1/0/0 |
| quinn | phone | revert | confirm-new-head | yes | #15 Phone PromptQueued(1) at 6350; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6475; PromptQueued(1) at 8870 | 1/1/0 |
| quinn | deep | parallel-actions | - | no | #15 Laptop PromptQueued(1) at 6250; #17 Phone Interrupted(7) at 6520 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 8970 | 1/1/0 |
| quinn | deep | actions-reconnect | - | no | #15 Laptop PromptQueued(1) at 6250; #17 Phone Interrupted(7) at 6455 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 33510 | 1/1/0 |
| quinn | deep | watch-only | - | no | #15 Laptop PromptQueued(1) at 6250 | 42 PromptQueued(1) at 6280 | 41 ControlDenied at 6850 | 1/0/0 |
| quinn | deep | permission | first-valid | no | #15 Laptop AnswerApplied(true) at 6230; #17 Phone AlreadyAnswered(true,Laptop) at 6535 | 51 AnswerApplied(true) at 6260; AnswerApplied(true) at 8360 | 52 AlreadyAnswered(true,Laptop) at 6850; AlreadyAnswered(true,Laptop) at 11680 | 1/0/0 |
| quinn | deep | permission | first-valid | yes | #16 Phone AnswerApplied(false) at 6535; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 6860; AnswerApplied(false) at 11495 | 0/1/0 |
| quinn | deep | permission | phone-resolver | no | #15 Laptop ResolverRequired(Phone) at 6230; #17 Phone AnswerApplied(false) at 6535 | 51 ResolverRequired(Phone) at 6260; ResolverRequired(Phone) at 8360 | 52 AnswerApplied(false) at 6850; AnswerApplied(false) at 11680 | 0/1/0 |
| quinn | deep | permission | phone-resolver | yes | #16 Phone AnswerApplied(false) at 6535; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 6860; AnswerApplied(false) at 11495 | 0/1/0 |
| quinn | deep | permission | hold-conflict | no | #15 Laptop VotePending at 6230; #17 Phone ConflictHeld at 6535 | 51 VotePending at 6260; VotePending at 8360 | 52 ConflictHeld at 6850; ConflictHeld at 11680 | 0/0/0 |
| quinn | deep | permission | hold-conflict | yes | #16 Phone VotePending at 6535; #20 Laptop ConflictHeld at 7070 | 51 ConflictHeld at 7100; ConflictHeld at 8360 | 52 VotePending at 6860; VotePending at 11495 | 0/0/0 |
| quinn | deep | revert | reject-stale | no | #15 Laptop Reverted(2,3) at 6290; #17 Phone StaleHead(1,2) at 6520 | 61 Reverted(2,3) at 6320 | 62 StaleHead(1,2) at 6855; StaleHead(1,2) at 12180 | 1/0/0 |
| quinn | deep | revert | reject-stale | yes | #16 Phone PromptQueued(1) at 6520; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6855; PromptQueued(1) at 11735 | 1/1/0 |
| quinn | deep | revert | append-at-new-head | no | #15 Laptop Reverted(2,3) at 6290; #17 Phone PromptQueued(2) at 6520 | 61 Reverted(2,3) at 6320 | 62 PromptQueued(2) at 6855; PromptQueued(2) at 12180 | 1/1/0 |
| quinn | deep | revert | append-at-new-head | yes | #16 Phone PromptQueued(1) at 6520; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6855; PromptQueued(1) at 11735 | 1/1/0 |
| quinn | deep | revert | confirm-new-head | no | #15 Laptop Reverted(2,3) at 6290; #17 Phone ConfirmHead(1,2) at 6520 | 61 Reverted(2,3) at 6320 | 62 ConfirmHead(1,2) at 6855; ConfirmHead(1,2) at 12180 | 1/0/0 |
| quinn | deep | revert | confirm-new-head | yes | #16 Phone PromptQueued(1) at 6520; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6855; PromptQueued(1) at 11735 | 1/1/0 |
| quiche | phone | parallel-actions | - | no | #15 Laptop PromptQueued(1) at 6250; #16 Phone Interrupted(7) at 6350 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 8495 | 1/1/0 |
| quiche | phone | actions-reconnect | - | no | #15 Laptop PromptQueued(1) at 6250; #16 Phone Interrupted(7) at 6350 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 19470 | 1/1/0 |
| quiche | phone | watch-only | - | no | #15 Laptop PromptQueued(1) at 6250 | 42 PromptQueued(1) at 6280 | 41 ControlDenied at 6800 | 1/0/0 |
| quiche | phone | permission | first-valid | no | #15 Laptop AnswerApplied(true) at 6230; #16 Phone AlreadyAnswered(true,Laptop) at 6350 | 51 AnswerApplied(true) at 6260; AnswerApplied(true) at 8360 | 52 AlreadyAnswered(true,Laptop) at 7145; AlreadyAnswered(true,Laptop) at 8835 | 1/0/0 |
| quiche | phone | permission | first-valid | yes | #15 Phone AnswerApplied(false) at 6360; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 6800; AnswerApplied(false) at 8725 | 0/1/0 |
| quiche | phone | permission | phone-resolver | no | #15 Laptop ResolverRequired(Phone) at 6230; #16 Phone AnswerApplied(false) at 6350 | 51 ResolverRequired(Phone) at 6260; ResolverRequired(Phone) at 8360 | 52 AnswerApplied(false) at 7145; AnswerApplied(false) at 8835 | 0/1/0 |
| quiche | phone | permission | phone-resolver | yes | #15 Phone AnswerApplied(false) at 6360; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 6800; AnswerApplied(false) at 8725 | 0/1/0 |
| quiche | phone | permission | hold-conflict | no | #15 Laptop VotePending at 6230; #16 Phone ConflictHeld at 6360 | 51 VotePending at 6260; VotePending at 8360 | 52 ConflictHeld at 6800; ConflictHeld at 8740 | 0/0/0 |
| quiche | phone | permission | hold-conflict | yes | #15 Phone VotePending at 6360; #20 Laptop ConflictHeld at 7070 | 51 ConflictHeld at 7100; ConflictHeld at 8360 | 52 VotePending at 6800; VotePending at 8725 | 0/0/0 |
| quiche | phone | revert | reject-stale | no | #15 Laptop Reverted(2,3) at 6290; #16 Phone StaleHead(1,2) at 6350 | 61 Reverted(2,3) at 6320 | 62 StaleHead(1,2) at 6800; StaleHead(1,2) at 8720 | 1/0/0 |
| quiche | phone | revert | reject-stale | yes | #15 Phone PromptQueued(1) at 6350; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6800; PromptQueued(1) at 8740 | 1/1/0 |
| quiche | phone | revert | append-at-new-head | no | #15 Laptop Reverted(2,3) at 6290; #16 Phone PromptQueued(2) at 6350 | 61 Reverted(2,3) at 6320 | 62 PromptQueued(2) at 6800; PromptQueued(2) at 8770 | 1/1/0 |
| quiche | phone | revert | append-at-new-head | yes | #15 Phone PromptQueued(1) at 6350; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6800; PromptQueued(1) at 8740 | 1/1/0 |
| quiche | phone | revert | confirm-new-head | no | #15 Laptop Reverted(2,3) at 6290; #16 Phone ConfirmHead(1,2) at 6330 | 61 Reverted(2,3) at 6320 | 62 ConfirmHead(1,2) at 7160; ConfirmHead(1,2) at 8725 | 1/0/0 |
| quiche | phone | revert | confirm-new-head | yes | #15 Phone PromptQueued(1) at 6350; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6800; PromptQueued(1) at 8740 | 1/1/0 |
| quiche | deep | parallel-actions | - | no | #15 Laptop PromptQueued(1) at 6250; #17 Phone Interrupted(7) at 6540 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 8800 | 1/1/0 |
| quiche | deep | actions-reconnect | - | no | #15 Laptop PromptQueued(1) at 6250; #17 Phone Interrupted(7) at 6550 | 42 PromptQueued(1) at 6280; PromptQueued(1) at 8290 | 41 Interrupted(7) at 26260 | 1/1/0 |
| quiche | deep | watch-only | - | no | #15 Laptop PromptQueued(1) at 6250 | 42 PromptQueued(1) at 6280 | 41 ControlDenied at 6820 | 1/0/0 |
| quiche | deep | permission | first-valid | no | #15 Laptop AnswerApplied(true) at 6230; #17 Phone AlreadyAnswered(true,Laptop) at 6560 | 51 AnswerApplied(true) at 6260; AnswerApplied(true) at 8360 | 52 AlreadyAnswered(true,Laptop) at 6845; AlreadyAnswered(true,Laptop) at 10815 | 1/0/0 |
| quiche | deep | permission | first-valid | yes | #16 Phone AnswerApplied(false) at 6560; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 6855; AnswerApplied(false) at 10285 | 0/1/0 |
| quiche | deep | permission | phone-resolver | no | #15 Laptop ResolverRequired(Phone) at 6230; #17 Phone AnswerApplied(false) at 6560 | 51 ResolverRequired(Phone) at 6260; ResolverRequired(Phone) at 8360 | 52 AnswerApplied(false) at 6845; AnswerApplied(false) at 10815 | 0/1/0 |
| quiche | deep | permission | phone-resolver | yes | #16 Phone AnswerApplied(false) at 6560; #20 Laptop AlreadyAnswered(false,Phone) at 7070 | 51 AlreadyAnswered(false,Phone) at 7100; AlreadyAnswered(false,Phone) at 8360 | 52 AnswerApplied(false) at 6855; AnswerApplied(false) at 10955 | 0/1/0 |
| quiche | deep | permission | hold-conflict | no | #15 Laptop VotePending at 6230; #17 Phone ConflictHeld at 6560 | 51 VotePending at 6260; VotePending at 8360 | 52 ConflictHeld at 6845; ConflictHeld at 10815 | 0/0/0 |
| quiche | deep | permission | hold-conflict | yes | #16 Phone VotePending at 6560; #20 Laptop ConflictHeld at 7070 | 51 ConflictHeld at 7100; ConflictHeld at 8360 | 52 VotePending at 6855; VotePending at 10955 | 0/0/0 |
| quiche | deep | revert | reject-stale | no | #15 Laptop Reverted(2,3) at 6290; #17 Phone StaleHead(1,2) at 6540 | 61 Reverted(2,3) at 6320 | 62 StaleHead(1,2) at 6825; StaleHead(1,2) at 10815 | 1/0/0 |
| quiche | deep | revert | reject-stale | yes | #16 Phone PromptQueued(1) at 6540; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6845; PromptQueued(1) at 10980 | 1/1/0 |
| quiche | deep | revert | append-at-new-head | no | #15 Laptop Reverted(2,3) at 6290; #17 Phone PromptQueued(2) at 6540 | 61 Reverted(2,3) at 6320 | 62 PromptQueued(2) at 6825; PromptQueued(2) at 10815 | 1/1/0 |
| quiche | deep | revert | append-at-new-head | yes | #16 Phone PromptQueued(1) at 6540; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6845; PromptQueued(1) at 10980 | 1/1/0 |
| quiche | deep | revert | confirm-new-head | no | #15 Laptop Reverted(2,3) at 6290; #17 Phone ConfirmHead(1,2) at 6540 | 61 Reverted(2,3) at 6320 | 62 ConfirmHead(1,2) at 6825; ConfirmHead(1,2) at 10815 | 1/0/0 |
| quiche | deep | revert | confirm-new-head | yes | #16 Phone PromptQueued(1) at 6540; #20 Laptop Reverted(2,3) at 7070 | 61 Reverted(2,3) at 7100 | 62 PromptQueued(1) at 6845; PromptQueued(1) at 10980 | 1/1/0 |

## Focus choice on both devices

| Engine | Phone link | Admission | Laptop correct / eligible | Phone correct / eligible |
| --- | --- | --- | --- | --- |
| quinn | phone | per-device | 86/86 | 39/39 |
| quinn | phone | shared-focus | 1/85 | 39/39 |
| quinn | deep | per-device | 86/86 | 27/27 |
| quinn | deep | shared-focus | 2/85 | 26/27 |
| quiche | phone | per-device | 86/86 | 36/36 |
| quiche | phone | shared-focus | 1/85 | 42/42 |
| quiche | deep | per-device | 86/86 | 19/19 |
| quiche | deep | shared-focus | 3/85 | 19/19 |

## Silent third-device expiry

| Engine | Other device links | Third retention | Last valid progress (ms) | Application expiry (ms) | Transport released (ms) | Bytes at expiry | Late interest rejected | Laptop p99 (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| quinn | phone | cursor-latest | 8565 | 20565 | 22065 | 48936 | yes | 30 |
| quinn | deep | cursor-latest | 8760 | 20760 | 22260 | 48936 | yes | 30 |
| quinn | phone | queue-all | 8550 | 20550 | 22050 | 3549616 | yes | 30 |
| quiche | phone | cursor-latest | 8580 | 20580 | 22080 | 14365 | yes | 30 |
| quiche | deep | cursor-latest | 8695 | 20695 | 22195 | 14064 | yes | 30 |
| quiche | phone | queue-all | 8575 | 20575 | 22075 | 3522151 | yes | 30 |

## Lease duration sensitivity

| Engine | Phone link | Lease (ms) | Wire-stall durable replay | Live restore-cut delay range (ms) | Silent-third expiry since last authenticated pulse (ms) | Max third tracked attachment B |
| --- | --- | --- | --- | --- | --- | --- |
| quinn | phone | 12000 | 2/5 | 13115–14945 (3 censored) | 12000 | 48936 |
| quinn | deep | 12000 | 0/5 | — (5 censored) | 12000 | 48936 |
| quinn | phone | 20000 | 4/5 | 7475–23920 (1 censored) | 20000 | 48936 |
| quinn | deep | 20000 | 3/5 | 6540–10575 (2 censored) | 20000 | 48936 |
| quinn | phone | 30000 | 5/5 | 7475–26200 | 30000 | 48936 |
| quinn | deep | 30000 | 5/5 | 6540–32575 | 30000 | 48936 |
| quiche | phone | 12000 | 1/5 | 2430 (4 censored) | 12000 | 28685 |
| quiche | deep | 12000 | 3/5 | 3530–12990 (2 censored) | 12000 | 29930 |
| quiche | phone | 20000 | 5/5 | 2430–6630 | 20000 | 28683 |
| quiche | deep | 20000 | 5/5 | 3530–12990 | 20000 | 29926 |
| quiche | phone | 30000 | 5/5 | 2430–7400 | 30000 | 28683 |
| quiche | deep | 30000 | 5/5 | 3530–14850 | 30000 | 29932 |
