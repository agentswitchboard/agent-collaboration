# Return-race receipts

**OBSERVED.** 420 unique cells. Times in ms from reported link return. Each cell is useful/current. Dash denotes censored at 30 seconds.

## quinn-bbr

| Scenario | Stock | Phone probe | Rebind/migrate | Race | Resume race | Faster ACK | Fresh only |
| --- | --- | --- | --- | --- | --- | --- | --- |
| late-10s | 10967/10967 | 10967/10967 | 438/438 | 100/100 (new) | 50/58 (new) | 11639/11639 | 100/100 |
| short-100ms | 25/79 | 25/79 | 25/100 | 25/79 (old) | 25/79 (old) | 25/79 | 100/100 |
| short-2s | 25/81 | 25/81 | 25/100 | 25/81 (old) | 25/81 (old) | 25/81 | 100/100 |
| long-12s | 13795/13795 | 13795/13795 | 411/411 | 100/100 (new) | 50/61 (new) | 12154/12154 | 100/100 |
| ack-lost | 5881/5881 | 1400/1400 | 1445/1445 | 3097/3097 (new) | 3147/3147 (new) | 2853/2853 | 3097/3097 |
| nat-port | 438/438 | 438/438 | 438/438 | 100/100 (new) | 50/58 (new) | 349/349 | 100/100 |
| hard-ip | -/- | -/- | 3715/3715 | 100/100 (new) | 50/100 (new) | -/- | 100/100 |
| foreign-queue | 10402/10402 | 10402/10402 | 6829/6829 | 4085/4151 (new) | 4030/4096 (new) | 11485/11485 | 4085/4151 |
| foreign-queue-short | 4030/5309 | 4030/5309 | 4030/5110 | 4030/5330 (old) | 4030/5326 (old) | 4030/5337 | 4097/4097 |
| one-attach | 10967/10967 | 10967/10967 | 438/438 | 10967/10967 (old) | 10967/10967 (old) | 11639/11639 | -/- |

## quiche-bbr2

| Scenario | Stock | Phone probe | Rebind/migrate | Race | Resume race | Faster ACK | Fresh only |
| --- | --- | --- | --- | --- | --- | --- | --- |
| late-10s | 462/462 | 462/462 | 468/- | 100/159 (new) | 51/142 (new) | 623/623 | 100/159 |
| short-100ms | 30/82 | 30/82 | 30/81 | 30/82 (old) | 30/82 (old) | 30/82 | 100/100 |
| short-2s | 131/131 | 131/131 | 303/- | 100/100 (new) | 51/51 (new) | 131/131 | 100/100 |
| long-12s | 2696/2696 | 2691/2691 | 497/- | 100/167 (new) | 51/151 (new) | 1177/1177 | 100/167 |
| ack-lost | 6265/6265 | 6256/6256 | 10535/15138 | 3102/3163 (new) | 3149/3209 (new) | 9225/9225 | 3102/3163 |
| nat-port | 1024/- | 1027/- | 467/- | 100/159 (new) | 51/142 (new) | 670/- | 100/159 |
| hard-ip | -/- | -/- | 468/- | 100/159 (new) | 51/142 (new) | -/- | 100/159 |
| foreign-queue | 4465/4465 | 4484/4484 | 7874/- | 4090/4404 (new) | 4040/4399 (new) | 4484/4484 | 4090/4353 |
| foreign-queue-short | 4030/4183 | 4030/4182 | 4030/4201 | 4030/4204 (old) | 4030/4209 (old) | 4030/4182 | 4101/4101 |
| one-attach | 462/462 | 462/462 | 468/- | 462/462 (old) | 462/462 (old) | 623/623 | -/- |

## Main schedule across controllers

| Library and controller | Stock | Probe | Rebind/migrate | Race | Resume race |
| --- | --- | --- | --- | --- | --- |
| quiche-bbr2 | 462/462 | 462/462 | 468/- | 100/159 | 51/142 |
| quiche-cubic | 5902/9215 | 5902/9215 | 320/- | 100/150 | 51/101 |
| quiche-reno | 5602/9116 | 5602/9116 | 298/- | 100/150 | 51/101 |
| quinn-bbr | 10967/10967 | 10967/10967 | 438/438 | 100/100 | 50/58 |
| quinn-cubic | 16554/16554 | 16554/16554 | 4546/4546 | 100/150 | 50/100 |
| quinn-reno | 16942/16942 | 16942/16942 | 4546/4546 | 100/150 | 50/100 |

## Old-connection diagnostics

| Stack | Scenario | Arm | Useful/current (ms) | Interest reached Router (ms) |
| --- | --- | --- | --- | --- |
| quiche | ack-lost | migrate-read | 3122/3319 | 3097 |
| quiche | hard-ip | migrate-read | 50/301 | 25 |
| quiche | late-10s | migrate-read | 50/301 | 25 |
| quiche | ack-lost | old-read | 1612/3301 | 1491 |
| quiche | hard-ip | old-read | -/- | - |
| quiche | late-10s | old-read | 388/511 | 240 |
| quiche | ack-lost | router-probe | 6270/6270 | - |
| quiche | hard-ip | router-probe | -/- | - |
| quiche | late-10s | router-probe | 462/462 | - |
| quinn | ack-lost | migrate-read | 1425/1473 | 1400 |
| quinn | hard-ip | migrate-read | 100/3857 | 25 |
| quinn | late-10s | migrate-read | 100/544 | 25 |
| quinn | ack-lost | old-read | 1458/1458 | 1400 |
| quinn | hard-ip | old-read | -/- | - |
| quinn | late-10s | old-read | 9897/11075 | 25 |
| quinn | ack-lost | router-probe | 5881/5881 | - |
| quinn | hard-ip | router-probe | -/- | - |
| quinn | late-10s | router-probe | 10967/10967 | - |

## Repetitions

| Stack | Scenario | Arm | Useful range | Current range | Winners |
| --- | --- | --- | --- | --- | --- |
| quiche | foreign-queue-short | stock | 4030–4030 | 4181–4183 | old |
| quiche | foreign-queue-short | phone-probe | 4030–4030 | 4181–4184 | old |
| quiche | foreign-queue-short | rebind | 4030–4030 | 4201–4201 | old |
| quiche | foreign-queue-short | race | 4030–4030 | 4203–4204 | old |
| quiche | foreign-queue-short | resume | 4030–4030 | 4208–4211 | old |
| quiche | foreign-queue-short | faster-ack | 4030–4030 | 4181–4182 | old |
| quiche | foreign-queue-short | fresh-only | 4101–4101 | 4101–4101 | new |
| quiche | late-10s | stock | 462–462 | 462–462 | old |
| quiche | late-10s | phone-probe | 462–462 | 462–462 | old |
| quiche | late-10s | rebind | 467–468 | — (3 censored) | old |
| quiche | late-10s | race | 100–100 | 159–159 | new |
| quiche | late-10s | resume | 51–51 | 142–142 | new |
| quiche | late-10s | faster-ack | 623–623 | 623–623 | old |
| quiche | late-10s | fresh-only | 100–100 | 159–159 | new |
| quiche | one-attach | stock | 462–462 | 462–462 | old |
| quiche | one-attach | phone-probe | 462–462 | 462–462 | old |
| quiche | one-attach | rebind | 468–468 | — (3 censored) | old |
| quiche | one-attach | race | 462–462 | 462–462 | old |
| quiche | one-attach | resume | 462–462 | 462–462 | old |
| quiche | one-attach | faster-ack | 623–623 | 623–623 | old |
| quiche | one-attach | fresh-only | — (3 censored) | — (3 censored) | - |
| quiche | short-100ms | stock | 30–30 | 82–82 | old |
| quiche | short-100ms | phone-probe | 30–30 | 82–82 | old |
| quiche | short-100ms | rebind | 30–30 | 81–81 | old |
| quiche | short-100ms | race | 30–30 | 82–82 | old |
| quiche | short-100ms | resume | 30–30 | 82–82 | old |
| quiche | short-100ms | faster-ack | 30–30 | 82–82 | old |
| quiche | short-100ms | fresh-only | 100–100 | 100–100 | new |
| quinn | foreign-queue-short | stock | 4030–4030 | 5309–5309 | old |
| quinn | foreign-queue-short | phone-probe | 4030–4030 | 5309–5309 | old |
| quinn | foreign-queue-short | rebind | 4030–4030 | 5110–5110 | old |
| quinn | foreign-queue-short | race | 4030–4030 | 5330–5330 | old |
| quinn | foreign-queue-short | resume | 4030–4030 | 5326–5326 | old |
| quinn | foreign-queue-short | faster-ack | 4030–4030 | 5337–5337 | old |
| quinn | foreign-queue-short | fresh-only | 4097–4097 | 4097–4097 | new |
| quinn | late-10s | stock | 10967–10967 | 10967–10967 | old |
| quinn | late-10s | phone-probe | 10967–10967 | 10967–10967 | old |
| quinn | late-10s | rebind | 438–438 | 438–438 | old |
| quinn | late-10s | race | 100–100 | 100–100 | new |
| quinn | late-10s | resume | 50–50 | 58–58 | new |
| quinn | late-10s | faster-ack | 11639–11639 | 11639–11639 | old |
| quinn | late-10s | fresh-only | 100–100 | 100–100 | new |
| quinn | one-attach | stock | 10967–10967 | 10967–10967 | old |
| quinn | one-attach | phone-probe | 10967–10967 | 10967–10967 | old |
| quinn | one-attach | rebind | 438–438 | 438–438 | old |
| quinn | one-attach | race | 10967–10967 | 10967–10967 | old |
| quinn | one-attach | resume | 10967–10967 | 10967–10967 | old |
| quinn | one-attach | faster-ack | 11639–11639 | 11639–11639 | old |
| quinn | one-attach | fresh-only | — (3 censored) | — (3 censored) | - |
| quinn | short-100ms | stock | 25–25 | 79–79 | old |
| quinn | short-100ms | phone-probe | 25–25 | 79–79 | old |
| quinn | short-100ms | rebind | 25–25 | 100–100 | old |
| quinn | short-100ms | race | 25–25 | 79–79 | old |
| quinn | short-100ms | resume | 25–25 | 79–79 | old |
| quinn | short-100ms | faster-ack | 25–25 | 79–79 | old |
| quinn | short-100ms | fresh-only | 100–100 | 100–100 | new |
