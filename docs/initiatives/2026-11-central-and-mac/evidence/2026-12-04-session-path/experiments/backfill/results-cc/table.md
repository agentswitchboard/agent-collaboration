| link | cell | runs ok / run | live median ms pooled (per-run range) | p99 pooled (per-run range) | worst | longest arrival gap ms (per-run range) | Δ median vs own control: pooled / median per run / runs within 50 ms | Δ p99 vs own control (median per run) | first 100 KB s median (range) | all history s median (range) | longest near-silent stretch from far side, s (max) | far-side loss % median |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| L5 | Cubic, live alone | 10 / 10 | 244.8 (175.4..511.2) | 4143.3 (534.8..4594.0) | 4657.0 | 463.6..3316.4 | - | - | - | - | 6 | 5.6 |
| L5 | BBR, live alone | 10 / 10 | 243.2 (171.6..332.3) | 657.8 (514.4..985.0) | 1067.8 | 366.9..734.7 | - | - | - | - | 1 | 4.9 |
| L5 | BBR + 0.5 MB unpaced | 10 / 10 | 877.7 (730.0..1004.6) | 1727.2 (1284.3..2339.0) | 2445.4 | 405.1..1229.4 | +646 / +585 / 0 of 10 | +883 | 1.04 (0.72..2.55) | 2.97 (2.63..3.70) | 1 | 5.0 |
| L5 | BBR + 0.5 MB paced 64 KiB/s | 10 / 10 | 312.7 (207.3..401.6) | 778.9 (515.0..824.1) | 876.1 | 387.4..691.3 | +86 / +67 / 4 of 10 | +27 | 2.00 (1.80..2.20) | 7.93 (7.90..8.27) | 3 | 5.0 |
| L5 | Cubic + 0.5 MB unpaced (reference) | 10 / 10 | 241.4 (205.8..353.0) | 2865.5 (395.7..3226.9) | 3294.3 | 206.5..3008.6 | -7 / -0 / 8 of 10 | +85 | 4.30 (3.35..9.03) | 11.32 (7.03..14.03) | 3 | 4.9 |
| L4 | Cubic, live alone | 10 / 10 | 10.2 (10.2..10.2) | 10.6 (10.5..10.7) | 27.1 | 23.6..29.7 | - | - | - | - | 0 | 0.0 |
| L4 | BBR, live alone | 10 / 10 | 10.2 (10.2..10.2) | 10.5 (10.4..10.6) | 26.6 | 23.3..37.6 | - | - | - | - | 0 | 0.0 |

bad runs: []
load 1-min 4.6..7.4
