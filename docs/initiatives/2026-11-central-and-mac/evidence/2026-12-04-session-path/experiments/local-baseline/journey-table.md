| Step | Local F / S | Good F / S | Phone F / S | Δ good / phone (settled median ms) | Screening |
|---|---:|---:|---:|---:|---|
| start/open | F 474/1387 (3); S 617/1500 (3) | F 434/517 (3); S 634/637 (3) | F 435/437 (3); S 1376/1388 (3) | 17 / 759 | under threshold / noticeable; total ≥1s |
| cold open request→paint | 84/117 (3) | 176/187 (3) | 935/937 (3) | 92 / 851 | under threshold / noticeable |
| live 20 s | 20/100 (120) | 56/513 (120) | 206/290 (120) | 36 / 186 | under threshold / noticeable |
| type | F 22/23 (3); S 22/23 (3) | F 23/29 (3); S 23/29 (3) | F 24/31 (3); S 24/31 (3) | 1 / 2 | under threshold / under threshold |
| prompt | F 28/29 (3); S 73/77 (3) | F 29/30 (3); S 132/134 (3) | F 29/29 (3); S 378/379 (3) | 59 / 305 | under threshold / noticeable |
| interrupt-arm | F 35/51 (3); S 35/51 (3) | F 37/44 (3); S 37/44 (3) | F 37/41 (3); S 37/41 (3) | 2 / 2 | under threshold / under threshold |
| interrupt | F 65/67 (3); S 65/67 (3) | F 221/229 (3); S 221/229 (3) | F 473/477 (3); S 473/477 (3) | 156 / 408 | noticeable / noticeable |
| scroll-1 | F 22/23 (3); S 22/23 (3) | F 23/23 (3); S 23/23 (3) | F 22/22 (3); S 22/22 (3) | 1 / 0 | under threshold / under threshold |
| scroll-2 | F 22/23 (3); S 22/23 (3) | F 21/22 (3); S 21/22 (3) | F 8/24 (3); S 8/24 (3) | -1 / -14 | under threshold / under threshold |
| scroll-3 | F 20/22 (3); S 20/22 (3) | F 20/21 (3); S 20/21 (3) | F 21/24 (3); S 21/24 (3) | 0 / 1 | under threshold / under threshold |
| scroll missing page | no row; reply 1/1 (3) | no row; reply 69/69 (3) | no row; reply 460/460 (3) | 68 / 459 (reply) | under threshold / noticeable |
| Home | F 37/45 (3); S 37/45 (3) | F 8/8 (3); S 5901/5902 (3) | F 8/9 (3); S 34701/34707 (3) | 5864 / 34664 | noticeable; total ≥1s / noticeable; total ≥1s |
| End | F 23/41 (3); S 68/83 (3) | F 23/24 (3); S 70/70 (3) | F 23/27 (3); S 69/77 (3) | 2 / 1 | under threshold / under threshold |
| switch cold B | F 32/54 (3); S 32/54 (3) | F 32/64 (3); S 902/919 (3) | F 33/35 (3); S 2531/2531 (3) | 870 / 2499 | noticeable / noticeable; total ≥1s |
| switch held A | F 32/62 (3); S 32/62 (3) | F 34/45 (3); S 34/45 (3) | F 33/35 (3); S 33/35 (3) | 2 / 1 | under threshold / under threshold |
| permission | F 33/51 (3); S 33/51 (3) | F 86/86 (3); S 86/86 (3) | F 349/351 (3); S 349/351 (3) | 53 / 316 | under threshold / noticeable |
| reopen | F 445/507 (3); S 529/586 (3) | F 451/454 (3); S 533/542 (3) | F 461/704 (3); S 601/900 (3) | 4 / 72 | under threshold / under threshold |
| cached reopen request→paint | 64/70 (3) | 62/64 (3) | 116/123 (3) | -2 / 52 | under threshold / under threshold |
| quit gracefully | F —; S 1496/1496 (1) | F —; S 1382/1382 (1) | F —; S 642/642 (1) | -114 / -854 | host variance / earlier / host variance / earlier |
| reopen after graceful quit | F 431/431 (1); S 511/511 (1) | F 508/508 (1); S 576/576 (1) | F 639/639 (1); S 735/735 (1) | 65 / 224 | under threshold / noticeable |
| missing page (second PageUp) | F 8/8 (1); S 8/8 (1) | F 9/9 (1); S 9/9 (1) | F 9/9 (1); S 9/9 (1) | 1 / 1 | under threshold / under threshold |
