load averages (1/5/15 min) at start/end of each repeat: { 18.44 20.50 17.85 }; { 19.43 20.67 18.10 }; { 19.43 20.67 18.10 }; { 19.55 20.16 18.08 }; { 19.55 20.16 18.08 }; { 18.89 20.10 18.21 }; { 18.89 20.10 18.21 }; { 13.74 18.34 17.68 }; { 13.74 18.34 17.68 }; { 13.78 17.67 17.48 }

## Memory (Bun, objects already parsed). Per repeat median and p99 over 2000 reads; then across 5 repeats: median of medians [min-max of medians], worst p99, worst single

| session items | which | mean page bytes | slice only: median [range] / worst p99 / worst | slice + JSON.stringify: median [range] / worst p99 / worst |
|---|---|---|---|---|
| 378 | newest | 75806 | 0.0001 [0.0001-0.0001] / 0.001 / 0.006 | 0.0481 [0.0480-0.0482] / 0.160 / 4.593 |
| 378 | at | 103608 | 0.0000 [0.0000-0.0000] / 0.001 / 0.020 | 0.0656 [0.0644-0.0662] / 0.262 / 0.871 |
| 10206 | newest | 100121 | 0.0001 [0.0001-0.0001] / 0.001 / 0.034 | 0.0690 [0.0681-0.0699] / 0.178 / 2.751 |
| 10206 | at | 101554 | 0.0001 [0.0001-0.0001] / 0.001 / 0.019 | 0.0724 [0.0694-0.0745] / 0.254 / 2.890 |

## SQLite warm (one open connection, prepared statement, repeated reads), ms

| session items | which | mean page bytes | median of medians [range] | worst p99 | worst single |
|---|---|---|---|---|---|
| 378 | newest | 75785 | 0.018 [0.017-0.019] | 0.187 | 1.659 |
| 378 | at | 102760 | 0.022 [0.020-0.022] | 0.173 | 1.021 |
| 10206 | newest | 100100 | 0.020 [0.019-0.020] | 0.082 | 0.951 |
| 10206 | at | 101360 | 0.029 [0.027-0.033] | 0.927 | 1.262 |

## SQLite first read in a fresh process, ms. 'clone' = APFS clone made just before (file data not in the page cache under that file); 'same' = original file (OS cache warm)

| file | session items | which | n | open+prepare median | first read median / p99 / worst | open to page median / worst | second read median |
|---|---|---|---|---|---|---|---|
| clone | 378 | newest | 10 | 1.51 | 1.11 / 1.41 / 1.41 | 2.57 / 3.29 | 0.036 |
| clone | 378 | at | 10 | 1.51 | 1.20 / 1.27 / 1.27 | 2.75 / 2.91 | 0.051 |
| clone | 10206 | newest | 10 | 1.44 | 0.95 / 1.08 / 1.08 | 2.46 / 2.56 | 0.043 |
| clone | 10206 | at | 10 | 1.47 | 1.01 / 1.05 / 1.05 | 2.49 / 2.81 | 0.038 |
| same | 378 | newest | 10 | 1.39 | 0.08 / 0.08 / 0.08 | 1.47 / 1.74 | 0.032 |
| same | 378 | at | 10 | 1.42 | 0.07 / 0.12 / 0.12 | 1.48 / 1.90 | 0.034 |
| same | 10206 | newest | 10 | 1.47 | 0.08 / 0.13 / 0.13 | 1.55 / 2.00 | 0.039 |
| same | 10206 | at | 10 | 1.33 | 0.07 / 0.09 / 0.09 | 1.40 / 1.65 | 0.035 |

## Keeping the replica current: one item rewritten at the live rate for 5 s, WAL mode. ms. Across 5 repeats

| live rate | transaction | durability | changes made (target) | commits | commit median / p99 / worst | busy ms per s (median [range]) | WAL max bytes | newest-page read during writes median / worst |
|---|---|---|---|---|---|---|---|---|
| 47/s x 23 B | per_change | NORMAL | 235 (235) | 235 | 0.044 / 2.396 / 19.86 | 2.64 [1.81-8.18] | 1961152 | 0.069 / 0.59 |
| 47/s x 23 B | batch100ms | NORMAL | 235 (235) | 49 | 0.068 / 3.321 / 3.32 | 0.76 [0.60-1.35] | 547992 | 0.066 / 0.15 |
| 363/s x 5 B | per_change | NORMAL | 1815 (1815) | 1815 | 0.029 / 0.834 / 18.65 | 16.97 [15.59-23.24] | 4124152 | 0.057 / 0.48 |
| 363/s x 5 B | batch100ms | NORMAL | 1815 (1815) | 49 | 0.107 / 3.318 / 3.32 | 1.35 [0.97-2.35] | 836392 | 0.071 / 1.48 |
| 47/s x 23 B | per_change | FULL | 235 (235) | 235 | 0.112 / 0.713 / 7.66 | 6.67 [4.50-8.14] | 1961152 | 0.069 / 0.19 |
| 47/s x 23 B | batch100ms | FULL | 235 (235) | 49 | 0.168 / 82.047 / 82.05 | 2.80 [1.85-18.75] | 547992 | 0.067 / 0.42 |
| 363/s x 5 B | per_change | FULL | 1815 (1815) | 1815 | 0.071 / 1.644 / 20.19 | 41.57 [28.36-47.83] | 4124152 | 0.058 / 0.16 |
| 363/s x 5 B | batch100ms | FULL | 1815 (1815) | 49 | 0.216 / 3.875 / 3.88 | 3.06 [2.58-3.25] | 836392 | 0.071 / 0.15 |
| 47/s x 23 B | per_change | FULL+fullfsync | 235 (235) | 235 | 0.397 / 13.524 / 15.97 | 23.41 [17.26-42.72] | 1961152 | 0.067 / 0.18 |
| 47/s x 23 B | batch100ms | FULL+fullfsync | 235 (235) | 49 | 0.665 / 14.709 / 14.71 | 7.19 [6.67-13.43] | 547992 | 0.067 / 0.35 |
| 363/s x 5 B | per_change | FULL+fullfsync | 1815 (1815) | 1815 | 0.256 / 3.890 / 14.04 | 126.01 [97.18-173.79] | 4124152 | 0.056 / 0.15 |
| 363/s x 5 B | batch100ms | FULL+fullfsync | 1815 (1815) | 49 | 0.844 / 52.535 / 52.54 | 10.07 [7.22-32.77] | 836392 | 0.069 / 0.15 |
