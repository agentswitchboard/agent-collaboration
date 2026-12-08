# Admission at phone focus switches · Quinn BBR

OBSERVED · Samples are daemon receipt-time budget observations, not packet order. Each row covers the first 1 s after receipt of the focus change. Near-full means ≤4 KiB room under the current total cap.

| Arm | Seed | Load start/end | First sample after focus ms | Width / total / focused debt KiB | Max focus debt in first second KiB | Samples near-full with focus debt <4 KiB | Samples background debt exceeds W |
|---|---:|---:|---:|---:|---:|---:|---:|
| fixed64 | 2002 | 11.5 / 12.2 | 0.0 | 64.0 / 43.2 / 0.0 | 0.0 | 103/154 | 0/154 |
| applied2 | 2002 | 12.2 / 16.4 | 0.0 | 32.0 / 11.2 / 0.0 | 58.4 | 56/130 | 0/130 |
| burst | 2002 | 15.9 / 15.5 | 0.0 | 64.0 / 135.3 / 0.0 | 97.7 | 0/129 | 65/129 |
| applied-burst | 2002 | 15.7 / 15.5 | 0.0 | 32.0 / 103.3 / 0.0 | 97.7 | 0/152 | 42/152 |
| burst | 2012 | 12.0 / 13.1 | 0.0 | 64.0 / 149.2 / 2.8 | 97.7 | 0/133 | 65/133 |
| applied-burst | 2012 | 12.0 / 11.5 | 0.0 | 32.0 / 108.8 / 0.0 | 97.7 | 0/159 | 85/159 |
| fixed64 | 2012 | 14.3 / 14.3 | 0.0 | 64.0 / 41.8 / 2.8 | 2.8 | 102/147 | 0/147 |
| applied2 | 2012 | 13.6 / 12.1 | 0.0 | 32.0 / 9.9 / 9.9 | 35.8 | 91/155 | 0/155 |
| applied-burst | 2022 | 11.8 / 14.6 | 0.0 | 32.0 / 111.6 / 0.0 | 97.7 | 0/116 | 44/116 |
| fixed64 | 2022 | 15.3 / 16.8 | 49.7 | 64.0 / 57.1 / 0.0 | 0.0 | 59/135 | 0/135 |
| applied2 | 2022 | 17.8 / 15.3 | 0.0 | 32.0 / 18.2 / 0.0 | 0.0 | 73/111 | 0/111 |
| burst | 2022 | 14.6 / 12.3 | 0.0 | 64.0 / 139.5 / 0.0 | 97.7 | 0/169 | 64/169 |
