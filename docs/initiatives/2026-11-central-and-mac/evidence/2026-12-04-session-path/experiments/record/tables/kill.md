# Mid-item process kill

OBSERVED — The worker killed itself with SIGKILL. Private frontier is the worker's own view just before death. Reopen includes setting up the connection and reading the recovered frontier. Marker write closes the open item and turn in one transaction.

| h | Mode | Arm | Signal | Visible B | Recovered B | Private frontier | Reopened frontier | After 2 markers | Reopen µs | Marker write µs | Integrity | 1-min load |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | live-only | L | SIGKILL | 621 | 0 | 1,814 | 1,814 | 1,816 | 599.0 | 448.0 | ok | 6.49 |
| 1 | live-only | S | SIGKILL | 621 | 0 | 1,814 | 1,814 | 1,816 | 594.7 | 318.3 | ok | 6.49 |
| 1 | live-only | H | SIGKILL | 621 | 0 | 1,814 | 1,814 | 1,816 | 613.0 | 283.7 | ok | 6.49 |
| 1 | live-only | P | SIGKILL | 621 | 0 | 1,814 | 1,814 | 1,816 | 655.0 | 341.8 | ok | 6.13 |
| 1 | grouped | L | SIGKILL | 621 | 460 | 2,435 | 2,434 | 2,436 | 615.2 | 279.6 | ok | 6.13 |
| 1 | grouped | S | SIGKILL | 621 | 460 | 2,435 | 2,434 | 2,436 | 5006.3 | 265.4 | ok | 6.13 |
| 1 | grouped | H | SIGKILL | 621 | 460 | 2,435 | 2,434 | 2,436 | 616.9 | 281.2 | ok | 6.13 |
| 1 | grouped | P | SIGKILL | 621 | 460 | 2,435 | 2,434 | 2,436 | 738.4 | 387.0 | ok | 6.13 |
| 10 | live-only | L | SIGKILL | 621 | 0 | 18,484 | 18,484 | 18,486 | 604.8 | 355.6 | ok | 5.69 |
| 10 | live-only | S | SIGKILL | 621 | 0 | 18,484 | 18,484 | 18,486 | 723.4 | 369.8 | ok | 5.99 |
| 10 | live-only | H | SIGKILL | 621 | 0 | 18,484 | 18,484 | 18,486 | 654.3 | 450.8 | ok | 5.99 |
| 10 | live-only | P | SIGKILL | 621 | 0 | 18,484 | 18,484 | 18,486 | 628.7 | 438.0 | ok | 6.44 |
| 10 | grouped | L | SIGKILL | 621 | 460 | 25,779 | 25,778 | 25,780 | 591.7 | 409.7 | ok | 5.97 |
| 10 | grouped | S | SIGKILL | 621 | 460 | 25,779 | 25,778 | 25,780 | 893.8 | 402.9 | ok | 6.23 |
| 10 | grouped | H | SIGKILL | 621 | 460 | 25,779 | 25,778 | 25,780 | 556.1 | 400.1 | ok | 5.73 |
| 10 | grouped | P | SIGKILL | 621 | 460 | 25,779 | 25,778 | 25,780 | 791.3 | 497.9 | ok | 5.79 |
