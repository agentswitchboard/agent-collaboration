# Paired differences per seed (A minus B); screen: R competitive if median paired p99 gap <= 50 ms, behind gap <= 1,000 ms per 20 s, command and page p99 gaps <= 100 ms

## clean / fg: r - d (n=20) median p99 -0.0, p50 -0.1, behind 0, cmd p99 -0.0, page p99 - -> PASS
90% bootstrap CI of median paired gap: p99 [-1, 1], behind [0, 0]; seeds where r has the worse p99: 10 of 20
per seed p99: 0:19, 1:3, 2:-15, 3:-2, 4:-7, 5:1, 6:0, 7:-1, 8:-1, 9:-0, 10:1, 11:0, 12:1, 13:-2, 14:-1, 15:0, 16:2, 17:-7, 18:8, 19:-3
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0, 10:0, 11:0, 12:0, 13:0, 14:0, 15:0, 16:0, 17:0, 18:0, 19:0
per seed cmd p99: 0:12, 1:-60, 2:-22, 3:20, 4:-35, 5:1, 6:9, 7:-1, 8:-5, 9:9, 10:10, 11:-1, 12:4, 13:-17, 14:5, 15:-3, 16:-28, 17:5, 18:2, 19:-5

## clean / fg: r-new - d-new (n=10) median p99 -0.1, p50 0.1, behind 0, cmd p99 4.2, page p99 - -> PASS
90% bootstrap CI of median paired gap: p99 [-0, 2], behind [0, 0]; seeds where r-new has the worse p99: 4 of 10
per seed p99: 0:24, 1:1, 2:21, 3:-0, 4:2, 5:-1, 6:-0, 7:-0, 8:-0, 9:-0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:28, 1:12, 2:47, 3:-9, 4:10, 5:2, 6:-3, 7:6, 8:-2, 9:-12

## clean / fg: r-ordered - d (n=10) median p99 -0.4, p50 0.2, behind 0, cmd p99 0.7, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2, 0], behind [0, 0]; seeds where r-ordered has the worse p99: 4 of 10
per seed p99: 0:-1, 1:3, 2:-9, 3:-2, 4:-4, 5:2, 6:0, 7:-2, 8:0, 9:-0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:-2, 1:-43, 2:11, 3:3, 4:-27, 5:9, 6:-7, 7:11, 8:-6, 9:8

## clean / fg: d-hist - d (n=10) median p99 -5.0, p50 -10.0, behind 0, cmd p99 7.7, page p99 - -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-15, 8], behind [0, 0]; seeds where d-hist has the worse p99: 4 of 10
per seed p99: 0:-16, 1:4, 2:55, 3:8, 4:215, 5:-2, 6:-8, 7:-13, 8:-16, 9:-16
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:177, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:-2, 1:71, 2:38, 3:5, 4:213, 5:15, 6:4, 7:6, 8:-3, 9:10

## clean / fg: r-new - r (n=10) median p99 0.6, p50 0.1, behind 0, cmd p99 3.8, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-0, 2], behind [0, 0]; seeds where r-new has the worse p99: 7 of 10
per seed p99: 0:3, 1:2, 2:11, 3:-0, 4:1, 5:-0, 6:-0, 7:1, 8:0, 9:0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:20, 1:9, 2:53, 3:-15, 4:9, 5:2, 6:-16, 7:6, 8:-1, 9:-9

## clean / fg: d-new - d (n=10) median p99 0.1, p50 -0.0, behind 0, cmd p99 -2.6, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2, 1], behind [0, 0]; seeds where d-new has the worse p99: 6 of 10
per seed p99: 0:-2, 1:4, 2:-25, 3:-2, 4:-8, 5:2, 6:0, 7:0, 8:0, 9:1
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:4, 1:-63, 2:-16, 3:15, 4:-36, 5:0, 6:-3, 7:-2, 8:-4, 9:12

## clean / six: r - d (n=20) median p99 -0.1, p50 -0.1, behind 0, cmd p99 -1.5, page p99 -2.8 -> PASS
90% bootstrap CI of median paired gap: p99 [-1, 2], behind [0, 0]; seeds where r has the worse p99: 9 of 20
per seed p99: 0:0, 1:10, 2:35, 3:-10, 4:12, 5:-1, 6:-1, 7:-3, 8:-0, 9:-0, 10:3, 11:12, 12:1, 13:-5, 14:-1, 15:-1, 16:-12, 17:0, 18:8, 19:-32
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0, 10:0, 11:0, 12:0, 13:0, 14:0, 15:0, 16:0, 17:0, 18:0, 19:0
per seed page p99: 0:-4, 1:-10, 2:60, 3:-3, 4:-74, 5:3, 6:-1, 7:45, 8:-9, 9:2, 10:53, 11:5, 12:-3, 13:7, 14:-8, 15:-14, 16:-2, 17:17, 18:-19, 19:-36
per seed cmd p99: 0:9, 1:83, 2:23, 3:10, 4:-39, 5:0, 6:-1, 7:7, 8:-28, 9:-5, 10:4, 11:-11, 12:-7, 13:-2, 14:39, 15:-6, 16:-16, 17:4, 18:-12, 19:-24

## clean / six: r-new - d-new (n=10) median p99 -0.6, p50 -0.1, behind 0, cmd p99 -2.3, page p99 -1.1 -> PASS
90% bootstrap CI of median paired gap: p99 [-5, -0], behind [0, 0]; seeds where r-new has the worse p99: 2 of 10
per seed p99: 0:-1, 1:9, 2:-10, 3:-5, 4:-12, 5:-2, 6:-0, 7:3, 8:-0, 9:-0
per seed behind: 0:0, 1:0, 2:2, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:-6, 1:-68, 2:79, 3:-6, 4:-12, 5:6, 6:-5, 7:3, 8:11, 9:4
per seed cmd p99: 0:-5, 1:14, 2:169, 3:-6, 4:-104, 5:1, 6:-5, 7:-4, 8:-0, 9:-1

## clean / six: r-ordered - d (n=10) median p99 -1.1, p50 -0.1, behind 0, cmd p99 2.1, page p99 12.7 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-4, -0], behind [0, 0]; seeds where r-ordered has the worse p99: 2 of 10
per seed p99: 0:-0, 1:-15, 2:-0, 3:-4, 4:24, 5:-2, 6:-2, 7:-5, 8:8, 9:-0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:-4, 1:-1, 2:-11, 3:44, 4:16, 5:15, 6:40, 7:5, 8:10, 9:19
per seed cmd p99: 0:19, 1:6, 2:24, 3:10, 4:1, 5:-2, 6:3, 7:-2, 8:-19, 9:-5

## clean / six: d-hist - d (n=10) median p99 -10.4, p50 -10.8, behind 0, cmd p99 -2.2, page p99 7.0 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-14, -4], behind [0, 0]; seeds where d-hist has the worse p99: 2 of 10
per seed p99: 0:-15, 1:-13, 2:-3, 3:-8, 4:98, 5:-9, 6:-12, 7:-17, 8:1, 9:-14
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:85, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:-7, 1:32, 2:260, 3:-4, 4:14, 5:2, 6:11, 7:-1, 8:18, 9:3
per seed cmd p99: 0:6, 1:-9, 2:-2, 3:15, 4:137, 5:-6, 6:4, 7:-2, 8:-14, 9:-2

## clean / six: r-new - r (n=10) median p99 -0.3, p50 0.0, behind 0, cmd p99 -2.2, page p99 2.7 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2, 0], behind [0, 0]; seeds where r-new has the worse p99: 3 of 10
per seed p99: 0:0, 1:-2, 2:-7, 3:1, 4:-9, 5:-0, 6:-1, 7:2, 8:-0, 9:-1
per seed behind: 0:0, 1:0, 2:2, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:-2, 1:-9, 2:19, 3:-7, 4:27, 5:2, 6:3, 7:-38, 8:21, 9:6
per seed cmd p99: 0:2, 1:-69, 2:107, 3:-11, 4:-19, 5:-2, 6:-3, 7:-8, 8:3, 9:1

## clean / six: d-new - d (n=10) median p99 -0.3, p50 -0.0, behind 0, cmd p99 0.5, page p99 1.0 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2, 2], behind [0, 0]; seeds where d-new has the worse p99: 5 of 10
per seed p99: 0:2, 1:-1, 2:38, 3:-4, 4:15, 5:1, 6:-2, 7:-4, 8:0, 9:-1
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:1, 1:49, 2:1, 3:-4, 4:-35, 5:-1, 6:7, 7:4, 8:0, 9:3
per seed cmd p99: 0:16, 1:0, 2:-39, 3:5, 4:46, 5:-2, 6:1, 7:4, 8:-25, 9:-4

## clean / outage: r - d (n=20) median p99 0.6, p50 0.1, behind -2, cmd p99 -6.9, page p99 -6.2 -> PASS
90% bootstrap CI of median paired gap: p99 [-2, 3], behind [-8, 4]; seeds where r has the worse p99: 10 of 20
per seed p99: 0:2, 1:5, 2:-99, 3:1, 4:-6, 5:-6, 6:3, 7:-0, 8:3, 9:7, 10:-2, 11:-6, 12:3, 13:-7, 14:3, 15:7, 16:-0, 17:-6, 18:-2, 19:2
per seed behind: 0:-7, 1:6, 2:-106, 3:8, 4:2, 5:-4, 6:16, 7:18, 8:-1, 9:-19, 10:4, 11:-9, 12:-20, 13:-8, 14:13, 15:23, 16:-1, 17:-17, 18:-3, 19:-16
per seed page p99: 0:-9, 1:40, 2:-128, 3:-0, 4:-92, 5:12, 6:43, 7:14, 8:-11, 9:-16, 10:-9, 11:13, 12:-71, 13:-23, 14:-29, 15:0, 16:-13, 17:-3, 18:7, 19:19
per seed cmd p99: 0:-7, 1:-7, 2:-114, 3:4, 4:3, 5:-5, 6:22, 7:13, 8:-12, 9:-12, 10:-13, 11:1, 12:-40, 13:-14, 14:8, 15:-20, 16:-13, 17:2, 18:7, 19:-12

## clean / outage: r-new - d-new (n=10) median p99 0.7, p50 0.2, behind -6, cmd p99 -3.4, page p99 -17.0 -> PASS
90% bootstrap CI of median paired gap: p99 [-1, 2], behind [-30, 1]; seeds where r-new has the worse p99: 6 of 10
per seed p99: 0:7, 1:2, 2:-58, 3:-1, 4:-0, 5:-2, 6:0, 7:2, 8:2, 9:1
per seed behind: 0:-14, 1:29, 2:-93, 3:-11, 4:-46, 5:-1, 6:1, 7:23, 8:1, 9:-46
per seed page p99: 0:0, 1:34, 2:-141, 3:-16, 4:-19, 5:-18, 6:-67, 7:13, 8:-7, 9:-34
per seed cmd p99: 0:-1, 1:29, 2:-116, 3:-16, 4:-58, 5:4, 6:-6, 7:15, 8:3, 9:-36

## clean / outage: r-ordered - d (n=10) median p99 0.5, p50 -0.1, behind -7, cmd p99 -10.5, page p99 -11.7 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-3, 6], behind [-15, 5]; seeds where r-ordered has the worse p99: 5 of 10
per seed p99: 0:5, 1:10, 2:-95, 3:9, 4:-0, 5:-3, 6:-1, 7:-4, 8:1, 9:6
per seed behind: 0:-18, 1:10, 2:-112, 3:-16, 4:12, 5:-12, 6:-3, 7:30, 8:-1, 9:-11
per seed page p99: 0:-12, 1:30, 2:-11, 3:-13, 4:-38, 5:-38, 6:14, 7:-37, 8:2, 9:-8
per seed cmd p99: 0:-14, 1:-18, 2:-144, 3:-15, 4:11, 5:-16, 6:-3, 7:28, 8:4, 9:-7

## clean / outage: d-hist - d (n=10) median p99 181.2, p50 -13.6, behind 112, cmd p99 139.0, page p99 195.0 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [149, 469], behind [88, 391]; seeds where d-hist has the worse p99: 10 of 10
per seed p99: 0:141, 1:629, 2:200, 3:156, 4:469, 5:761, 6:101, 7:162, 8:272, 9:142
per seed behind: 0:79, 1:528, 2:96, 3:92, 4:391, 5:653, 6:71, 7:128, 8:198, 9:88
per seed page p99: 0:109, 1:673, 2:228, 3:112, 4:352, 5:746, 6:130, 7:162, 8:238, 9:117
per seed cmd p99: 0:105, 1:601, 2:112, 3:121, 4:458, 5:747, 6:93, 7:157, 8:234, 9:114

## clean / outage: r-new - r (n=10) median p99 1.2, p50 -0.1, behind -10, cmd p99 -6.7, page p99 -0.7 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-5, 4], behind [-20, -5]; seeds where r-new has the worse p99: 6 of 10
per seed p99: 0:4, 1:2, 2:-13, 3:4, 4:7, 5:7, 6:-4, 7:-5, 8:0, 9:-6
per seed behind: 0:-13, 1:24, 2:-66, 3:-26, 4:-8, 5:17, 6:-11, 7:-8, 8:-21, 9:-5
per seed page p99: 0:1, 1:48, 2:40, 3:-30, 4:57, 5:-1, 6:-83, 7:-10, 8:-17, 9:-0
per seed cmd p99: 0:-1, 1:31, 2:-74, 3:-35, 4:-8, 5:17, 6:-23, 7:-6, 8:-9, 9:-3

## clean / outage: d-new - d (n=10) median p99 0.3, p50 -0.2, behind -3, cmd p99 -6.1, page p99 4.6 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2, 2], behind [-14, 13]; seeds where d-new has the worse p99: 5 of 10
per seed p99: 0:-1, 1:5, 2:-53, 3:7, 4:1, 5:2, 6:-2, 7:-7, 8:1, 9:-0
per seed behind: 0:-6, 1:1, 2:-79, 3:-8, 4:40, 5:13, 6:4, 7:-14, 8:-23, 9:22
per seed page p99: 0:-9, 1:54, 2:54, 3:-14, 4:-17, 5:28, 6:27, 7:-9, 8:-22, 9:18
per seed cmd p99: 0:-7, 1:-5, 2:-72, 3:-15, 4:54, 5:7, 6:5, 7:-7, 8:-24, 9:20

## deep / fg: r - d (n=20) median p99 -0.7, p50 -0.1, behind 0, cmd p99 5.6, page p99 - -> PASS
90% bootstrap CI of median paired gap: p99 [-1, -0], behind [0, 0]; seeds where r has the worse p99: 6 of 20
per seed p99: 0:1, 1:-7, 2:-5, 3:-0, 4:1, 5:2, 6:-2, 7:-0, 8:3, 9:-0, 10:1, 11:-1, 12:-1, 13:-1, 14:3, 15:-3, 16:-1, 17:-4, 18:-1, 19:-1
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0, 10:0, 11:0, 12:0, 13:0, 14:0, 15:0, 16:0, 17:0, 18:0, 19:0
per seed cmd p99: 0:5, 1:-65, 2:5, 3:-2, 4:8, 5:-4, 6:-4, 7:-12, 8:17, 9:4, 10:7, 11:-2, 12:32, 13:4, 14:21, 15:6, 16:6, 17:19, 18:16, 19:13

## deep / fg: r-new - d-new (n=10) median p99 0.1, p50 0.0, behind 0, cmd p99 -4.4, page p99 - -> PASS
90% bootstrap CI of median paired gap: p99 [-1, 0], behind [0, 0]; seeds where r-new has the worse p99: 6 of 10
per seed p99: 0:1, 1:-2, 2:-3, 3:0, 4:-1, 5:0, 6:-1, 7:0, 8:2, 9:0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:-6, 1:-22, 2:12, 3:-6, 4:-37, 5:-4, 6:-5, 7:7, 8:7, 9:3

## deep / fg: r-ordered - d (n=10) median p99 0.1, p50 0.1, behind 0, cmd p99 -0.4, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1, 2], behind [0, 0]; seeds where r-ordered has the worse p99: 6 of 10
per seed p99: 0:5, 1:-13, 2:4, 3:-4, 4:2, 5:1, 6:0, 7:-1, 8:-0, 9:0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:16, 1:-86, 2:103, 3:1, 4:4, 5:-2, 6:-5, 7:-12, 8:1, 9:-2

## deep / fg: d-hist - d (n=10) median p99 -11.3, p50 -10.2, behind 0, cmd p99 14.9, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-15, -4], behind [0, 0]; seeds where d-hist has the worse p99: 2 of 10
per seed p99: 0:-5, 1:-9, 2:0, 3:-4, 4:32, 5:-15, 6:-13, 7:-15, 8:-15, 9:-19
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:17, 1:21, 2:24, 3:-1, 4:25, 5:30, 6:-9, 7:-10, 8:13, 9:-1

## deep / fg: r-new - r (n=10) median p99 -0.6, p50 -0.0, behind 0, cmd p99 -2.0, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1, -0], behind [0, 0]; seeds where r-new has the worse p99: 3 of 10
per seed p99: 0:-1, 1:-9, 2:7, 3:-1, 4:-1, 5:-1, 6:0, 7:0, 8:-2, 9:-0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:-6, 1:2, 2:16, 3:-3, 4:-13, 5:-3, 6:0, 7:4, 8:-9, 9:-1

## deep / fg: d-new - d (n=10) median p99 -0.3, p50 0.0, behind 0, cmd p99 1.1, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1, 1], behind [0, 0]; seeds where d-new has the worse p99: 3 of 10
per seed p99: 0:-0, 1:-15, 2:5, 3:-2, 4:1, 5:1, 6:-0, 7:-1, 8:-0, 9:-0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed cmd p99: 0:5, 1:-41, 2:9, 3:2, 4:32, 5:-3, 6:1, 7:-14, 8:1, 9:-0

## deep / six: r - d (n=20) median p99 -0.3, p50 0.0, behind 0, cmd p99 -0.7, page p99 0.0 -> PASS
90% bootstrap CI of median paired gap: p99 [-2, 1], behind [0, 0]; seeds where r has the worse p99: 10 of 20
per seed p99: 0:-2, 1:0, 2:48, 3:-4, 4:15, 5:-1, 6:0, 7:1, 8:3, 9:-2, 10:-9, 11:-15, 12:-4, 13:-2, 14:16, 15:3, 16:-1, 17:4, 18:-6, 19:1
per seed behind: 0:0, 1:0, 2:19, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0, 10:0, 11:0, 12:0, 13:0, 14:0, 15:0, 16:0, 17:0, 18:0, 19:0
per seed page p99: 0:-5, 1:-7, 2:168, 3:37, 4:-5, 5:-1, 6:2, 7:3, 8:-0, 9:0, 10:0, 11:1, 12:-11, 13:5, 14:-23, 15:6, 16:-10, 17:30, 18:-0, 19:49
per seed cmd p99: 0:-7, 1:18, 2:-14, 3:-1, 4:8, 5:5, 6:5, 7:0, 8:-1, 9:-1, 10:10, 11:-7, 12:-2, 13:26, 14:58, 15:-9, 16:-4, 17:34, 18:-31, 19:-8

## deep / six: r-new - d-new (n=10) median p99 -1.5, p50 0.0, behind 0, cmd p99 1.7, page p99 -2.9 -> PASS
90% bootstrap CI of median paired gap: p99 [-5, 3], behind [0, 0]; seeds where r-new has the worse p99: 5 of 10
per seed p99: 0:3, 1:-11, 2:-4, 3:-10, 4:8, 5:3, 6:1, 7:-3, 8:-5, 9:0
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:4, 1:-53, 2:-6, 3:28, 4:-8, 5:-4, 6:-8, 7:-2, 8:6, 9:-2
per seed cmd p99: 0:13, 1:-18, 2:-7, 3:9, 4:-3, 5:4, 6:17, 7:30, 8:-1, 9:-1

## deep / six: r-ordered - d (n=10) median p99 1.2, p50 0.1, behind 0, cmd p99 0.5, page p99 2.9 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-3, 6], behind [0, 0]; seeds where r-ordered has the worse p99: 5 of 10
per seed p99: 0:-2, 1:-7, 2:-3, 3:13, 4:15, 5:6, 6:5, 7:-3, 8:4, 9:-2
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:-6, 1:21, 2:4, 3:8, 4:3, 5:-4, 6:12, 7:3, 8:2, 9:-1
per seed cmd p99: 0:9, 1:31, 2:-9, 3:18, 4:-1, 5:-0, 6:13, 7:-6, 8:1, 9:-1

## deep / six: d-hist - d (n=10) median p99 -3.3, p50 -11.5, behind 0, cmd p99 3.4, page p99 1.4 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-6, 2], behind [0, 0]; seeds where d-hist has the worse p99: 4 of 10
per seed p99: 0:-2, 1:-14, 2:-4, 3:17, 4:20, 5:2, 6:1, 7:-8, 8:-6, 9:-6
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:23, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:-1, 1:-8, 2:6, 3:1, 4:5, 5:2, 6:5, 7:7, 8:1, 9:0
per seed cmd p99: 0:12, 1:68, 2:-25, 3:14, 4:95, 5:-1, 6:6, 7:-4, 8:-2, 9:1

## deep / six: r-new - r (n=10) median p99 -0.3, p50 -0.1, behind 0, cmd p99 -0.7, page p99 1.7 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-3, 3], behind [0, 0]; seeds where r-new has the worse p99: 5 of 10
per seed p99: 0:4, 1:3, 2:-46, 3:5, 4:-7, 5:2, 6:-2, 7:-3, 8:-2, 9:2
per seed behind: 0:0, 1:0, 2:-19, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:9, 1:3, 2:-168, 3:5, 4:8, 5:-1, 6:0, 7:-2, 8:6, 9:0
per seed cmd p99: 0:23, 1:-8, 2:-12, 3:8, 4:-7, 5:-2, 6:11, 7:26, 8:-2, 9:0

## deep / six: d-new - d (n=10) median p99 0.7, p50 0.0, behind 0, cmd p99 -1.0, page p99 4.6 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1, 6], behind [0, 0]; seeds where d-new has the worse p99: 5 of 10
per seed p99: 0:-0, 1:13, 2:6, 3:10, 4:-0, 5:-2, 6:-3, 7:1, 8:5, 9:-1
per seed behind: 0:0, 1:0, 2:0, 3:0, 4:0, 5:0, 6:0, 7:0, 8:0, 9:0
per seed page p99: 0:-1, 1:49, 2:6, 3:13, 4:11, 5:1, 6:11, 7:3, 8:0, 9:2
per seed cmd p99: 0:3, 1:28, 2:-19, 3:-2, 4:4, 5:-1, 6:-1, 7:-4, 8:-2, 9:0

## deep / outage: r - d (n=20) median p99 0.8, p50 0.0, behind 4, cmd p99 3.3, page p99 3.6 -> PASS
90% bootstrap CI of median paired gap: p99 [-0, 2], behind [0, 15]; seeds where r has the worse p99: 13 of 20
per seed p99: 0:-1, 1:2, 2:0, 3:5, 4:2, 5:-0, 6:2, 7:0, 8:1, 9:-0, 10:6, 11:0, 12:7, 13:2, 14:9, 15:3, 16:-0, 17:-0, 18:-0, 19:-2
per seed behind: 0:-5, 1:47, 2:58, 3:19, 4:-3, 5:60, 6:-2, 7:0, 8:-0, 9:-4, 10:15, 11:53, 12:10, 13:0, 14:3, 15:9, 16:3, 17:-4, 18:16, 19:5
per seed page p99: 0:33, 1:62, 2:57, 3:50, 4:-44, 5:39, 6:-5, 7:2, 8:-9, 9:18, 10:17, 11:51, 12:5, 13:-5, 14:-2, 15:-9, 16:-13, 17:-3, 18:2, 19:28
per seed cmd p99: 0:14, 1:77, 2:87, 3:15, 4:-7, 5:99, 6:7, 7:3, 8:1, 9:17, 10:14, 11:81, 12:1, 13:-0, 14:-31, 15:-13, 16:4, 17:-4, 18:-4, 19:-15

## deep / outage: r-new - d-new (n=10) median p99 0.0, p50 0.0, behind -1, cmd p99 -1.8, page p99 -8.6 -> PASS
90% bootstrap CI of median paired gap: p99 [-2, 3], behind [-12, 0]; seeds where r-new has the worse p99: 5 of 10
per seed p99: 0:-13, 1:4, 2:-2, 3:4, 4:10, 5:-2, 6:0, 7:1, 8:-17, 9:-0
per seed behind: 0:-12, 1:-1, 2:-1, 3:4, 4:-24, 5:0, 6:-11, 7:0, 8:-15, 9:7
per seed page p99: 0:-21, 1:-21, 2:-10, 3:72, 4:73, 5:-9, 6:18, 7:-2, 8:-8, 9:-30
per seed cmd p99: 0:0, 1:-9, 2:-5, 3:-3, 4:275, 5:3, 6:17, 7:-1, 8:-16, 9:-53

## deep / outage: r-ordered - d (n=10) median p99 0.9, p50 0.0, behind 1, cmd p99 7.2, page p99 -2.9 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1, 2], behind [0, 10]; seeds where r-ordered has the worse p99: 6 of 10
per seed p99: 0:1, 1:-1, 2:-7, 3:2, 4:9, 5:1, 6:1, 7:-1, 8:2, 9:-1
per seed behind: 0:2, 1:10, 2:52, 3:1, 4:10, 5:62, 6:-3, 7:-0, 8:1, 9:0
per seed page p99: 0:-7, 1:-37, 2:-80, 3:47, 4:3, 5:23, 6:-3, 7:1, 8:-13, 9:-3
per seed cmd p99: 0:-6, 1:28, 2:80, 3:2, 4:9, 5:81, 6:5, 7:1, 8:0, 9:22

## deep / outage: d-hist - d (n=10) median p99 131.8, p50 -13.1, behind 10, cmd p99 206.2, page p99 142.9 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [114, 201], behind [-71, 78]; seeds where d-hist has the worse p99: 10 of 10
per seed p99: 0:134, 1:130, 2:48, 3:201, 4:284, 5:304, 6:104, 7:125, 8:98, 9:138
per seed behind: 0:23, 1:-71, 2:22, 3:78, 4:235, 5:119, 6:-2, 7:-180, 8:-69, 9:-121
per seed page p99: 0:167, 1:-28, 2:102, 3:238, 4:252, 5:202, 6:120, 7:-60, 8:105, 9:166
per seed cmd p99: 0:74, 1:337, 2:49, 3:151, 4:223, 5:446, 6:47, 7:190, 8:358, 9:380

## deep / outage: r-new - r (n=10) median p99 -0.8, p50 -0.1, behind -2, cmd p99 -7.0, page p99 -4.4 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2, 0], behind [-8, 3]; seeds where r-new has the worse p99: 3 of 10
per seed p99: 0:-14, 1:9, 2:-1, 3:-2, 4:2, 5:-1, 6:-2, 7:-0, 8:-1, 9:0
per seed behind: 0:-5, 1:-14, 2:-2, 3:-10, 4:-1, 5:3, 6:-10, 7:3, 8:2, 9:7
per seed page p99: 0:-49, 1:-92, 2:2, 3:-13, 4:118, 5:-7, 6:24, 7:-2, 8:16, 9:-22
per seed cmd p99: 0:-14, 1:-55, 2:25, 3:-12, 4:279, 5:-17, 6:14, 7:-2, 8:2, 9:-18

## deep / outage: d-new - d (n=10) median p99 -0.2, p50 -0.1, behind 11, cmd p99 11.8, page p99 3.7 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2, 1], behind [2, 34]; seeds where d-new has the worse p99: 5 of 10
per seed p99: 0:-2, 1:6, 2:1, 3:-2, 4:-6, 5:1, 6:-1, 7:-1, 8:17, 9:0
per seed behind: 0:2, 1:34, 2:57, 3:5, 4:21, 5:63, 6:-1, 7:3, 8:17, 9:-4
per seed page p99: 0:5, 1:-9, 2:68, 3:-35, 4:1, 5:42, 6:1, 7:2, 8:15, 9:25
per seed cmd p99: 0:-0, 1:30, 2:117, 3:5, 4:-4, 5:79, 6:5, 7:2, 8:19, 9:52

## deep / deep-x: r - d (n=10) median p99 8.2, p50 -0.0, behind -16, cmd p99 1.0, page p99 - -> PASS
90% bootstrap CI of median paired gap: p99 [-6, 13], behind [-35, -5]; seeds where r has the worse p99: 6 of 10
per seed p99: 0:-10, 1:-86, 2:13, 3:-12, 4:-0, 5:14, 6:21, 7:10, 8:14, 9:6
per seed behind: 0:-32, 1:-125, 2:-2, 3:11, 4:-21, 5:-11, 6:1, 7:-39, 8:-39, 9:-11
per seed cmd p99: 0:-6, 1:3, 2:2, 3:-6, 4:-34, 5:22, 6:-3, 7:9, 8:5, 9:-0

## deep / deep-x: r-new - d-new (n=10) median p99 252.5, p50 -0.0, behind -27, cmd p99 -720.6, page p99 - -> FAIL(p99)
90% bootstrap CI of median paired gap: p99 [242, 270], behind [-37, -18]; seeds where r-new has the worse p99: 10 of 10
per seed p99: 0:237, 1:257, 2:244, 3:238, 4:242, 5:280, 6:271, 7:248, 8:309, 9:260
per seed behind: 0:-37, 1:-152, 2:-43, 3:-12, 4:-24, 5:-31, 6:-24, 7:-8, 8:-30, 9:2
per seed cmd p99: 0:-731, 1:-790, 2:-677, 3:-762, 4:-748, 5:-464, 6:-710, 7:-812, 8:-629, 9:-651

## deep / deep-x: r-ordered - d (n=10) median p99 2.5, p50 0.1, behind -24, cmd p99 5.6, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-6, 9], behind [-46, 14]; seeds where r-ordered has the worse p99: 7 of 10
per seed p99: 0:1, 1:-6, 2:9, 3:-95, 4:39, 5:12, 6:1, 7:4, 8:5, 9:-16
per seed behind: 0:-58, 1:18, 2:8, 3:-42, 4:-52, 5:-13, 6:34, 7:-51, 8:-35, 9:20
per seed cmd p99: 0:-9, 1:-7, 2:6, 3:5, 4:17, 5:31, 6:0, 7:11, 8:12, 9:-14

## deep / deep-x: d-hist - d (n=10) median p99 -2135.9, p50 -15.8, behind -26, cmd p99 60.6, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2149, -2130], behind [-58, -7]; seeds where d-hist has the worse p99: 0 of 10
per seed p99: 0:-2134, 1:-2147, 2:-2041, 3:-2152, 4:-2121, 5:-2131, 6:-2150, 7:-2130, 8:-2138, 9:-2153
per seed behind: 0:-64, 1:-36, 2:18, 3:-55, 4:-62, 5:-7, 6:51, 7:-72, 8:-7, 9:-15
per seed cmd p99: 0:459, 1:38, 2:45, 3:50, 4:64, 5:84, 6:59, 7:62, 8:54, 9:204

## deep / deep-x: r-new - r (n=10) median p99 -1789.9, p50 0.0, behind 19, cmd p99 41.1, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1804, -1744], behind [17, 25]; seeds where r-new has the worse p99: 0 of 10
per seed p99: 0:-1792, 1:-1707, 2:-1718, 3:-1804, 4:-1788, 5:-1766, 6:-1804, 7:-1805, 8:-1744, 9:-1805
per seed behind: 0:6, 1:25, 2:18, 3:17, 4:18, 5:16, 6:20, 7:39, 8:20, 9:37
per seed cmd p99: 0:40, 1:34, 2:36, 3:32, 4:66, 5:43, 6:42, 7:17, 8:103, 9:45

## deep / deep-x: d-new - d (n=10) median p99 -2040.9, p50 0.1, behind 30, cmd p99 757.2, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-2051, -2032], behind [16, 45]; seeds where d-new has the worse p99: 0 of 10
per seed p99: 0:-2039, 1:-2049, 2:-1950, 3:-2053, 4:-2029, 5:-2032, 6:-2054, 7:-2043, 8:-2039, 9:-2058
per seed behind: 0:12, 1:52, 2:59, 3:41, 4:21, 5:36, 6:45, 7:8, 8:10, 9:24
per seed cmd p99: 0:766, 1:827, 2:715, 3:788, 4:780, 5:530, 6:749, 7:838, 8:737, 9:695

## phone / fg: r - d (n=20) median p99 12.2, p50 0.3, behind 156, cmd p99 -35.4, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-148, 70], behind [-229, 403]; seeds where r has the worse p99: 11 of 20
per seed p99: 0:452, 1:10, 2:96, 3:35, 4:-270, 5:104, 6:-37, 7:-170, 8:-148, 9:23, 10:337, 11:-163, 12:140, 13:-247, 14:106, 15:15, 16:75, 17:-368, 18:-47, 19:-430
per seed behind: 0:1172, 1:218, 2:403, 3:356, 4:-116, 5:90, 6:-548, 7:-890, 8:-575, 9:801, 10:416, 11:-1047, 12:286, 13:-1537, 14:94, 15:709, 16:1338, 17:-1168, 18:802, 19:-169
per seed cmd p99: 0:-417, 1:-165, 2:-36, 3:-43, 4:-52, 5:-17, 6:331, 7:232, 8:-60, 9:-232, 10:-65, 11:187, 12:52, 13:263, 14:-164, 15:333, 16:624, 17:5, 18:-35, 19:-117

## phone / fg: r-new - d-new (n=20) median p99 -8.5, p50 0.3, behind -15, cmd p99 -1.3, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-25, 5], behind [-392, 179]; seeds where r-new has the worse p99: 7 of 20
per seed p99: 0:-4, 1:-41, 2:-69, 3:-43, 4:11, 5:31, 6:-25, 7:-18, 8:-8, 9:-9, 10:-12, 11:-52, 12:27, 13:-50, 14:22, 15:-0, 16:9, 17:18, 18:55, 19:-125
per seed behind: 0:4, 1:-969, 2:-833, 3:-225, 4:513, 5:1518, 6:-560, 7:63, 8:-31, 9:358, 10:541, 11:-138, 12:493, 13:-668, 14:-1036, 15:0, 16:-488, 17:90, 18:410, 19:-970
per seed cmd p99: 0:-195, 1:-377, 2:-215, 3:-2, 4:-241, 5:359, 6:790, 7:27, 8:7, 9:-93, 10:356, 11:659, 12:-335, 13:278, 14:459, 15:-6, 16:-282, 17:-1, 18:26, 19:-309

## phone / fg: r-expire - d (n=20) median p99 38.9, p50 0.6, behind 216, cmd p99 -28.3, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-59, 169], behind [-354, 1037]; seeds where r-expire has the worse p99: 13 of 20
per seed p99: 0:146, 1:30, 2:-122, 3:173, 4:-403, 5:645, 6:48, 7:236, 8:-124, 9:23, 10:335, 11:-261, 12:176, 13:-260, 14:710, 15:5, 16:162, 17:-368, 18:1046, 19:-271
per seed behind: 0:1337, 1:752, 2:-876, 3:-354, 4:-432, 5:1096, 6:-186, 7:-279, 8:-565, 9:296, 10:1305, 11:-1227, 12:2096, 13:-1477, 14:1037, 15:136, 16:2806, 17:-1154, 18:1207, 19:493
per seed cmd p99: 0:-81, 1:-312, 2:-124, 3:70, 4:-61, 5:-260, 6:599, 7:-44, 8:-428, 9:-256, 10:252, 11:10, 12:367, 13:-13, 14:-565, 15:311, 16:278, 17:65, 18:239, 19:-69

## phone / fg: r-ordered - d (n=10) median p99 246.6, p50 9.1, behind 2940, cmd p99 -106.1, page p99 - -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [120, 389], behind [1837, 3499]; seeds where r-ordered has the worse p99: 8 of 10
per seed p99: 0:272, 1:221, 2:758, 3:143, 4:-436, 5:389, 6:296, 7:-14, 8:97, 9:450
per seed behind: 0:2835, 1:3259, 2:3790, 3:3575, 4:946, 5:3499, 6:1090, 7:1837, 8:3045, 9:1894
per seed cmd p99: 0:-728, 1:-321, 2:-189, 3:90, 4:-38, 5:-258, 6:339, 7:88, 8:567, 9:-174

## phone / fg: d-hist - d (n=10) median p99 -318.0, p50 2.1, behind -1490, cmd p99 -10.2, page p99 - -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-447, -168], behind [-2096, -653]; seeds where d-hist has the worse p99: 2 of 10
per seed p99: 0:-168, 1:13, 2:-504, 3:348, 4:-594, 5:-271, 6:-183, 7:-421, 8:-365, 9:-447
per seed behind: 0:-647, 1:-61, 2:-3186, 3:-614, 4:-2420, 5:-692, 6:-1214, 7:-1766, 8:-1772, 9:-2230
per seed cmd p99: 0:-300, 1:43, 2:-168, 3:53, 4:8, 5:76, 6:706, 7:-28, 8:-96, 9:-269

## phone / fg: r-new - r (n=20) median p99 -309.7, p50 -2.3, behind -1359, cmd p99 -0.8, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-361, -237], behind [-1959, -1057]; seeds where r-new has the worse p99: 0 of 20
per seed p99: 0:-585, 1:-136, 2:-588, 3:-260, 4:-519, 5:-315, 6:-125, 7:-214, 8:-180, 9:-405, 10:-460, 11:-291, 12:-361, 13:-205, 14:-304, 15:-237, 16:-317, 17:-105, 18:-345, 19:-457
per seed behind: 0:-1636, 1:-659, 2:-3723, 3:-1977, 4:-2045, 5:-194, 6:-634, 7:-1057, 8:-1422, 9:-2501, 10:-378, 11:-1296, 12:-1083, 13:-1134, 14:-2347, 15:-1873, 16:-2668, 17:-646, 18:-895, 19:-2591
per seed cmd p99: 0:40, 1:-490, 2:-30, 3:84, 4:-2, 5:66, 6:789, 7:-262, 8:5, 9:-58, 10:-4, 11:169, 12:-388, 13:-2, 14:367, 15:1, 16:-599, 17:9, 18:33, 19:-240

## phone / fg: d-new - d (n=20) median p99 -285.4, p50 -2.6, behind -1509, cmd p99 -37.9, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-395, -222], behind [-1966, -1165]; seeds where d-new has the worse p99: 0 of 20
per seed p99: 0:-129, 1:-85, 2:-423, 3:-183, 4:-800, 5:-242, 6:-137, 7:-367, 8:-319, 9:-373, 10:-111, 11:-403, 12:-248, 13:-402, 14:-220, 15:-222, 16:-251, 17:-491, 18:-446, 19:-761
per seed behind: 0:-468, 1:528, 2:-2486, 3:-1396, 4:-2675, 5:-1622, 6:-622, 7:-2010, 8:-1966, 9:-2058, 10:-503, 11:-2205, 12:-1290, 13:-2002, 14:-1217, 15:-1165, 16:-842, 17:-1903, 18:-502, 19:-1790
per seed cmd p99: 0:-181, 1:-278, 2:148, 3:44, 4:187, 5:-310, 6:329, 7:-57, 8:-62, 9:-198, 10:-425, 11:-303, 12:-1, 13:-17, 14:-256, 15:339, 16:307, 17:14, 18:-28, 19:-48

## phone / six: r - d (n=20) median p99 -40.0, p50 0.8, behind 224, cmd p99 21.6, page p99 10.3 -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-130, 84], behind [-111, 354]; seeds where r has the worse p99: 9 of 20
per seed p99: 0:356, 1:-45, 2:-130, 3:103, 4:-515, 5:87, 6:82, 7:164, 8:230, 9:-191, 10:-265, 11:132, 12:-122, 13:-184, 14:-35, 15:-78, 16:84, 17:17, 18:-272, 19:-382
per seed behind: 0:2116, 1:328, 2:257, 3:830, 4:-399, 5:117, 6:-111, 7:845, 8:-201, 9:432, 10:215, 11:143, 12:-338, 13:-132, 14:552, 15:-184, 16:354, 17:234, 18:-398, 19:1686
per seed page p99: 0:354, 1:367, 2:-171, 3:3, 4:-605, 5:215, 6:68, 7:633, 8:425, 9:130, 10:-316, 11:124, 12:9, 13:-266, 14:-321, 15:12, 16:-35, 17:305, 18:-413, 19:-274
per seed cmd p99: 0:94, 1:-406, 2:-21, 3:-337, 4:1, 5:-3, 6:16, 7:344, 8:18, 9:-273, 10:621, 11:28, 12:323, 13:26, 14:35, 15:-58, 16:-113, 17:375, 18:658, 19:414

## phone / six: r-new - d-new (n=20) median p99 -0.6, p50 0.1, behind 67, cmd p99 -7.2, page p99 29.5 -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-7, 1], behind [-20, 200]; seeds where r-new has the worse p99: 10 of 20
per seed p99: 0:82, 1:8, 2:5, 3:386, 4:-286, 5:-7, 6:1, 7:33, 8:-4, 9:-2, 10:-99, 11:1, 12:-16, 13:1, 14:1, 15:-79, 16:-10, 17:-10, 18:2, 19:-7
per seed behind: 0:151, 1:58, 2:755, 3:582, 4:-191, 5:177, 6:306, 7:-682, 8:-33, 9:-491, 10:-506, 11:200, 12:-774, 13:-4, 14:913, 15:48, 16:251, 17:205, 18:-20, 19:76
per seed page p99: 0:-38, 1:42, 2:167, 3:89, 4:253, 5:-67, 6:-19, 7:75, 8:-110, 9:17, 10:-722, 11:129, 12:61, 13:-47, 14:-235, 15:86, 16:370, 17:-136, 18:195, 19:-433
per seed cmd p99: 0:454, 1:-278, 2:16, 3:-90, 4:419, 5:-415, 6:396, 7:-124, 8:-25, 9:-7, 10:61, 11:-5, 12:-299, 13:-7, 14:42, 15:-47, 16:-46, 17:258, 18:-37, 19:5

## phone / six: r-expire - d (n=20) median p99 -75.5, p50 0.2, behind -35, cmd p99 2.2, page p99 50.9 -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-188, 27], behind [-422, 176]; seeds where r-expire has the worse p99: 8 of 20
per seed p99: 0:365, 1:-487, 2:10, 3:514, 4:-514, 5:-188, 6:148, 7:40, 8:542, 9:-309, 10:-509, 11:45, 12:-180, 13:-298, 14:-99, 15:-163, 16:91, 17:-29, 18:-52, 19:-388
per seed behind: 0:-1, 1:-2375, 2:379, 3:1490, 4:-927, 5:-851, 6:262, 7:444, 8:19, 9:-197, 10:-861, 11:311, 12:176, 13:-214, 14:225, 15:-778, 16:158, 17:-69, 18:-300, 19:-648
per seed page p99: 0:127, 1:349, 2:-164, 3:243, 4:-751, 5:267, 6:180, 7:57, 8:-44, 9:336, 10:-341, 11:51, 12:51, 13:-243, 14:-316, 15:-27, 16:96, 17:-46, 18:-108, 19:120
per seed cmd p99: 0:-5, 1:-711, 2:-11, 3:4, 4:2, 5:331, 6:-339, 7:2, 8:-350, 9:-316, 10:391, 11:2, 12:361, 13:69, 14:37, 15:-35, 16:-39, 17:332, 18:387, 19:6

## phone / six: r-ordered - d (n=10) median p99 137.0, p50 65.0, behind 4174, cmd p99 40.3, page p99 112.8 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-44, 305], behind [3558, 5660]; seeds where r-ordered has the worse p99: 6 of 10
per seed p99: 0:515, 1:-19, 2:-44, 3:394, 4:-715, 5:-121, 6:216, 7:371, 8:169, 9:105
per seed behind: 0:6514, 1:3558, 2:2371, 3:5640, 4:2554, 5:3972, 6:4030, 7:5815, 8:4317, 9:5660
per seed page p99: 0:427, 1:278, 2:-131, 3:-233, 4:-490, 5:176, 6:-82, 7:731, 8:49, 9:317
per seed cmd p99: 0:75, 1:-328, 2:-9, 3:66, 4:-66, 5:299, 6:315, 7:326, 8:14, 9:-295

## phone / six: d-hist - d (n=10) median p99 -428.1, p50 -5.0, behind -2681, cmd p99 1.6, page p99 256.7 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-718, -191], behind [-3267, -1900]; seeds where d-hist has the worse p99: 1 of 10
per seed p99: 0:-182, 1:-760, 2:-616, 3:-201, 4:-1200, 5:-503, 6:119, 7:-190, 8:-353, 9:-718
per seed behind: 0:-1358, 1:-3770, 2:-4725, 3:-2920, 4:-3267, 5:-2941, 6:-1241, 7:-1448, 8:-2442, 9:-2443
per seed page p99: 0:483, 1:416, 2:-361, 3:-133, 4:-631, 5:247, 6:355, 7:677, 8:266, 9:22
per seed cmd p99: 0:43, 1:-358, 2:16, 3:-60, 4:13, 5:-21, 6:3, 7:81, 8:-0, 9:-290

## phone / six: r-new - r (n=20) median p99 -475.9, p50 -3.6, behind -2727, cmd p99 -18.1, page p99 -62.3 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-531, -378], behind [-3181, -2396]; seeds where r-new has the worse p99: 0 of 20
per seed p99: 0:-452, 1:-692, 2:-521, 3:-53, 4:-815, 5:-589, 6:-350, 7:-330, 8:-578, 9:-523, 10:-531, 11:-427, 12:-660, 13:-397, 14:-378, 15:-254, 16:-534, 17:-180, 18:-263, 19:-500
per seed behind: 0:-3134, 1:-3986, 2:-4318, 3:-3531, 4:-3284, 5:-3259, 6:-2236, 7:-2263, 8:-2707, 9:-3122, 10:-3104, 11:-2748, 12:-2679, 13:-2462, 14:-1979, 15:-1688, 16:-2396, 17:-227, 18:-2135, 19:-4939
per seed page p99: 0:-136, 1:-348, 2:155, 3:170, 4:338, 5:-318, 6:-68, 7:-167, 8:-482, 9:-164, 10:-243, 11:107, 12:-499, 13:-56, 14:112, 15:309, 16:352, 17:-319, 18:319, 19:-50
per seed cmd p99: 0:405, 1:-258, 2:52, 3:269, 4:418, 5:-9, 6:33, 7:-380, 8:-373, 9:-49, 10:-207, 11:-19, 12:-319, 13:-17, 14:42, 15:2, 16:396, 17:-114, 18:-350, 19:-355

## phone / six: d-new - d (n=20) median p99 -467.4, p50 -2.7, behind -2552, cmd p99 18.6, page p99 22.6 -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-656, -335], behind [-2968, -2294]; seeds where d-new has the worse p99: 0 of 20
per seed p99: 0:-178, 1:-745, 2:-656, 3:-335, 4:-1045, 5:-495, 6:-270, 7:-199, 8:-345, 9:-712, 10:-697, 11:-296, 12:-766, 13:-581, 14:-413, 15:-253, 16:-440, 17:-153, 18:-537, 19:-875
per seed behind: 0:-1168, 1:-3716, 2:-4816, 3:-3282, 4:-3492, 5:-3319, 6:-2654, 7:-736, 8:-2875, 9:-2198, 10:-2384, 11:-2804, 12:-2243, 13:-2590, 14:-2340, 15:-1920, 16:-2294, 17:-198, 18:-2513, 19:-3328
per seed page p99: 0:255, 1:-23, 2:-184, 3:84, 4:-520, 5:-35, 6:19, 7:392, 8:53, 9:-50, 10:163, 11:102, 12:-551, 13:-275, 14:26, 15:235, 16:-52, 17:123, 18:-289, 19:109
per seed cmd p99: 0:44, 1:-387, 2:15, 3:21, 4:0, 5:403, 6:-347, 7:89, 8:-331, 9:-315, 10:353, 11:14, 12:302, 13:16, 14:35, 15:-10, 16:328, 17:3, 18:345, 19:54

## phone / outage: r - d (n=20) median p99 -9.9, p50 -0.7, behind -172, cmd p99 30.6, page p99 -70.6 -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-43, 11], behind [-553, 144]; seeds where r has the worse p99: 8 of 20
per seed p99: 0:10, 1:-23, 2:1219, 3:-78, 4:-26, 5:11, 6:50, 7:371, 8:150, 9:-18, 10:1091, 11:-45, 12:-1285, 13:15, 14:-1086, 15:-0, 16:-2, 17:-43, 18:-324, 19:-517
per seed behind: 0:217, 1:393, 2:-852, 3:-1057, 4:-290, 5:-1018, 6:-236, 7:-107, 8:1083, 9:-812, 10:191, 11:-1236, 12:649, 13:1301, 14:-1377, 15:-553, 16:917, 17:-281, 18:70, 19:40
per seed page p99: 0:19, 1:-182, 2:729, 3:-195, 4:97, 5:-617, 6:-22, 7:7, 8:-142, 9:-196, 10:-442, 11:212, 12:-1563, 13:208, 14:640, 15:-399, 16:-212, 17:67, 18:-119, 19:292
per seed cmd p99: 0:27, 1:350, 2:489, 3:-318, 4:-281, 5:-444, 6:152, 7:35, 8:-10, 9:-111, 10:-647, 11:377, 12:-38, 13:400, 14:-522, 15:49, 16:126, 17:-86, 18:111, 19:430

## phone / outage: r-new - d-new (n=20) median p99 25.4, p50 -0.2, behind 239, cmd p99 -36.0, page p99 40.0 -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-26, 46], behind [-54, 370]; seeds where r-new has the worse p99: 11 of 20
per seed p99: 0:46, 1:56, 2:33, 3:-15, 4:247, 5:294, 6:45, 7:18, 8:60, 9:57, 10:-18, 11:-29, 12:-26, 13:-269, 14:98, 15:-35, 16:-44, 17:-33, 18:38, 19:-179
per seed behind: 0:-1048, 1:489, 2:1090, 3:-1424, 4:-132, 5:-54, 6:188, 7:459, 8:261, 9:222, 10:257, 11:280, 12:-56, 13:993, 14:497, 15:-160, 16:374, 17:-672, 18:72, 19:524
per seed page p99: 0:-98, 1:127, 2:660, 3:1007, 4:-261, 5:-204, 6:410, 7:10, 8:68, 9:12, 10:-670, 11:342, 12:-610, 13:198, 14:225, 15:142, 16:-270, 17:-192, 18:1611, 19:-1348
per seed cmd p99: 0:77, 1:-387, 2:27, 3:-434, 4:507, 5:-417, 6:-29, 7:-74, 8:-58, 9:-59, 10:-19, 11:-43, 12:49, 13:-16, 14:652, 15:-26, 16:590, 17:-57, 18:-1072, 19:-577

## phone / outage: r-expire - d (n=20) median p99 -34.4, p50 -1.3, behind 425, cmd p99 45.1, page p99 -40.3 -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-48, -19], behind [-141, 801]; seeds where r-expire has the worse p99: 4 of 20
per seed p99: 0:-48, 1:-27, 2:-34, 3:-95, 4:48, 5:-411, 6:77, 7:-37, 8:-36, 9:-26, 10:-19, 11:-35, 12:-1365, 13:-1, 14:-1065, 15:-18, 16:126, 17:12, 18:-359, 19:-528
per seed behind: 0:986, 1:456, 2:-1311, 3:485, 4:837, 5:-1160, 6:571, 7:-683, 8:1956, 9:-1565, 10:1092, 11:-860, 12:801, 13:1041, 14:-712, 15:-2, 16:1822, 17:-141, 18:395, 19:157
per seed page p99: 0:71, 1:-640, 2:-44, 3:554, 4:-1037, 5:441, 6:693, 7:182, 8:-58, 9:166, 10:-1486, 11:124, 12:-764, 13:253, 14:421, 15:-37, 16:-70, 17:-280, 18:-159, 19:-77
per seed cmd p99: 0:-22, 1:286, 2:97, 3:2, 4:143, 5:-134, 6:693, 7:51, 8:8, 9:26, 10:40, 11:-87, 12:4, 13:303, 14:-324, 15:385, 16:151, 17:-58, 18:111, 19:60

## phone / outage: r-ordered - d (n=10) median p99 59.0, p50 121.8, behind 2789, cmd p99 64.6, page p99 -232.5 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [16, 1058], behind [2189, 3401]; seeds where r-ordered has the worse p99: 7 of 10
per seed p99: 0:61, 1:-50, 2:1337, 3:-26, 4:-5, 5:820, 6:57, 7:1196, 8:41, 9:1295
per seed behind: 0:3323, 1:2133, 2:1340, 3:2244, 4:3235, 5:2344, 6:2169, 7:4775, 8:4083, 9:3480
per seed page p99: 0:-569, 1:-342, 2:84, 3:-254, 4:-695, 5:4, 6:-252, 7:-213, 8:681, 9:-211
per seed cmd p99: 0:-75, 1:343, 2:696, 3:43, 4:86, 5:-124, 6:96, 7:10, 8:450, 9:-72

## phone / outage: d-hist - d (n=10) median p99 169.1, p50 -10.8, behind -2296, cmd p99 239.0, page p99 -3.2 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [71, 247], behind [-2605, -1772]; seeds where d-hist has the worse p99: 9 of 10
per seed p99: 0:143, 1:-35, 2:135, 3:7, 4:195, 5:1176, 6:221, 7:15, 8:273, 9:247
per seed behind: 0:-2532, 1:-960, 2:-4927, 3:-2605, 4:-2400, 5:-2191, 6:-2097, 7:-1772, 8:-925, 9:-2858
per seed page p99: 0:76, 1:1326, 2:-258, 3:214, 4:-1009, 5:2623, 6:-275, 7:1344, 8:-147, 9:-82
per seed cmd p99: 0:-95, 1:1728, 2:262, 3:216, 4:1, 5:2504, 6:13, 7:-255, 8:411, 9:1132

## phone / outage: r-new - r (n=20) median p99 -11.8, p50 -7.8, behind -2132, cmd p99 -35.2, page p99 63.2 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-80, 25], behind [-2548, -1824]; seeds where r-new has the worse p99: 9 of 20
per seed p99: 0:-44, 1:47, 2:-1244, 3:18, 4:284, 5:-80, 6:-30, 7:-402, 8:-126, 9:49, 10:-1214, 11:336, 12:-132, 13:25, 14:361, 15:-14, 16:-10, 17:29, 18:3, 19:-1315
per seed behind: 0:-2784, 1:-2137, 2:-3832, 3:-3801, 4:-2116, 5:-2499, 6:-1896, 7:-2128, 8:-1687, 9:-1824, 10:-1784, 11:-747, 12:-3380, 13:-1552, 14:-2477, 15:-1739, 16:-4137, 17:-1004, 18:-2657, 19:-2548
per seed page p99: 0:-178, 1:-19, 2:-410, 3:928, 4:45, 5:267, 6:208, 7:291, 8:-18, 9:431, 10:-1356, 11:15, 12:742, 13:547, 14:-195, 15:359, 16:-586, 17:81, 18:1257, 19:-90
per seed cmd p99: 0:-26, 1:-320, 2:-397, 3:-114, 4:925, 5:-91, 6:-42, 7:-88, 8:-36, 9:98, 10:29, 11:-562, 12:32, 13:-34, 14:605, 15:-31, 16:537, 17:56, 18:-100, 19:-353

## phone / outage: d-new - d (n=20) median p99 -40.5, p50 -10.1, behind -2489, cmd p99 35.0, page p99 -163.7 -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-80, -11], behind [-2858, -2226]; seeds where d-new has the worse p99: 6 of 20
per seed p99: 0:-80, 1:-32, 2:-57, 3:-45, 4:11, 5:-363, 6:-25, 7:-48, 8:-36, 9:-27, 10:-105, 11:320, 12:-1391, 13:309, 14:-822, 15:21, 16:32, 17:19, 18:-359, 19:-1653
per seed behind: 0:-1519, 1:-2233, 2:-5774, 3:-3434, 4:-2274, 5:-3463, 6:-2320, 7:-2694, 8:-865, 9:-2858, 10:-1849, 11:-2263, 12:-2675, 13:-1244, 14:-4351, 15:-2132, 16:-3593, 17:-612, 18:-2658, 19:-3032
per seed page p99: 0:-62, 1:-328, 2:-340, 3:-274, 4:403, 5:-146, 6:-224, 7:288, 8:-228, 9:222, 10:-1128, 11:-115, 12:-211, 13:557, 14:220, 15:-181, 16:-528, 17:340, 18:-473, 19:1551
per seed cmd p99: 0:-76, 1:418, 2:65, 3:3, 4:137, 5:-118, 6:139, 7:21, 8:12, 9:47, 10:-599, 11:-142, 12:-54, 13:382, 14:-569, 15:43, 16:73, 17:27, 18:1084, 19:655

## phone / lossmark: r - d (n=10) median p99 -64.9, p50 0.0, behind -267, cmd p99 -33.9, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-190, 33], behind [-530, -44]; seeds where r has the worse p99: 4 of 10
per seed p99: 0:33, 1:18, 2:-252, 3:117, 4:-182, 5:337, 6:-115, 7:-198, 8:-15, 9:-565
per seed behind: 0:-432, 1:-102, 2:-44, 3:-620, 4:495, 5:1, 6:-440, 7:-681, 8:-1796, 9:-90
per seed cmd p99: 0:18, 1:-58, 2:-427, 3:-215, 4:-970, 5:-9, 6:589, 7:99, 8:-107, 9:280

## phone / lossmark: r-new - d-new (n=10) median p99 -3.5, p50 0.5, behind -256, cmd p99 56.1, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-8, 288], behind [-627, -110]; seeds where r-new has the worse p99: 4 of 10
per seed p99: 0:-4, 1:19, 2:-8, 3:-26, 4:-6, 5:427, 6:-13, 7:288, 8:-3, 9:422
per seed behind: 0:-297, 1:-884, 2:365, 3:-928, 4:-215, 5:746, 6:-110, 7:-369, 8:-1254, 9:-178
per seed cmd p99: 0:378, 1:48, 2:-2, 3:276, 4:20, 5:50, 6:-9, 7:268, 8:62, 9:270

## phone / lossmark: r-expire - d (n=10) median p99 -120.2, p50 0.5, behind -846, cmd p99 9.2, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-213, 108], behind [-1461, -297]; seeds where r-expire has the worse p99: 4 of 10
per seed p99: 0:44, 1:109, 2:-253, 3:675, 4:-213, 5:-335, 6:-115, 7:-187, 8:-126, 9:172
per seed behind: 0:-454, 1:-732, 2:-140, 3:-961, 4:-269, 5:-1627, 6:-1295, 7:-1507, 8:-2716, 9:484
per seed cmd p99: 0:-16, 1:14, 2:-47, 3:36, 4:-581, 5:52, 6:679, 7:666, 8:-137, 9:4

## phone / lossmark: r-ordered - d (n=10) median p99 272.8, p50 28.7, behind 4229, cmd p99 5.3, page p99 - -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [92, 436], behind [3216, 4731]; seeds where r-ordered has the worse p99: 9 of 10
per seed p99: 0:774, 1:298, 2:434, 3:130, 4:32, 5:521, 6:92, 7:248, 8:436, 9:-505
per seed behind: 0:4043, 1:4731, 2:5011, 3:3216, 4:3628, 5:4994, 6:2312, 7:4454, 8:4414, 9:2172
per seed cmd p99: 0:-33, 1:-34, 2:323, 3:7, 4:-667, 5:293, 6:3, 7:271, 8:-122, 9:86

## phone / lossmark: d-hist - d (n=10) median p99 -364.1, p50 4.0, behind -3070, cmd p99 -14.2, page p99 - -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-577, -157], behind [-3526, -2392]; seeds where d-hist has the worse p99: 2 of 10
per seed p99: 0:-166, 1:29, 2:-547, 3:-157, 4:-579, 5:-577, 6:186, 7:-408, 8:-320, 9:-1017
per seed behind: 0:-1703, 1:-1956, 2:-3745, 3:-2829, 4:-3344, 5:-2831, 6:-2142, 7:-3308, 8:-4319, 9:-3628
per seed cmd p99: 0:337, 1:-49, 2:32, 3:-269, 4:-623, 5:21, 6:346, 7:25, 8:-117, 9:-369

## phone / lossmark: r-new - r (n=10) median p99 -205.9, p50 -1.9, behind -1312, cmd p99 76.9, page p99 - -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-339, -112], behind [-1552, -809]; seeds where r-new has the worse p99: 2 of 10
per seed p99: 0:-161, 1:-112, 2:-486, 3:-305, 4:-339, 5:-415, 6:-134, 7:148, 8:-250, 9:49
per seed behind: 0:272, 1:-680, 2:-1300, 3:-1552, 4:-2144, 5:-1325, 6:-1255, 7:-809, 8:-1421, 9:-1763
per seed cmd p99: 0:-7, 1:52, 2:604, 3:483, 4:341, 5:102, 6:-258, 7:191, 8:24, 9:-23

## phone / lossmark: d-new - d (n=10) median p99 -299.9, p50 -2.5, behind -1510, cmd p99 -10.6, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-515, -180], behind [-1708, -1121]; seeds where d-new has the worse p99: 0 of 10
per seed p99: 0:-124, 1:-112, 2:-730, 3:-162, 4:-515, 5:-505, 6:-236, 7:-338, 8:-262, 9:-938
per seed behind: 0:137, 1:102, 2:-1708, 3:-1243, 4:-1434, 5:-2070, 6:-1585, 7:-1121, 8:-1963, 9:-1675
per seed cmd p99: 0:-366, 1:-55, 2:179, 3:-8, 4:-649, 5:42, 6:339, 7:23, 8:-145, 9:-13

## phone / revack: r - d (n=10) median p99 -28.9, p50 1.0, behind 627, cmd p99 11.0, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-96, 154], behind [90, 1175]; seeds where r has the worse p99: 4 of 10
per seed p99: 0:-54, 1:11, 2:-338, 3:-96, 4:-4, 5:367, 6:154, 7:-82, 8:-163, 9:683
per seed behind: 0:1271, 1:90, 2:-351, 3:-43, 4:150, 5:1079, 6:828, 7:3130, 8:426, 9:1179
per seed cmd p99: 0:163, 1:358, 2:154, 3:-691, 4:-19, 5:219, 6:-21, 7:-765, 8:-32, 9:41

## phone / revack: r-new - d-new (n=10) median p99 -9.4, p50 0.5, behind -126, cmd p99 -163.0, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-21, 50], behind [-609, 109]; seeds where r-new has the worse p99: 4 of 10
per seed p99: 0:98, 1:34, 2:-77, 3:52, 4:66, 5:-13, 6:-10, 7:-110, 8:-9, 9:-21
per seed behind: 0:-408, 1:1079, 2:-986, 3:-112, 4:-609, 5:-140, 6:666, 7:9, 8:109, 9:-954
per seed cmd p99: 0:-497, 1:510, 2:-585, 3:-142, 4:-59, 5:-184, 6:497, 7:-515, 8:-444, 9:438

## phone / revack: r-expire - d (n=10) median p99 -6.5, p50 2.2, behind 782, cmd p99 30.6, page p99 - -> PASS; per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-207, 197], behind [-321, 1104]; seeds where r-expire has the worse p99: 5 of 10
per seed p99: 0:-29, 1:16, 2:-143, 3:-271, 4:-379, 5:221, 6:221, 7:-282, 8:173, 9:280
per seed behind: 0:1085, 1:-410, 2:564, 3:-1082, 4:-1251, 5:2143, 6:1000, 7:1104, 8:440, 9:2456
per seed cmd p99: 0:26, 1:364, 2:582, 3:-731, 4:-192, 5:-502, 6:147, 7:14, 8:302, 9:35

## phone / revack: r-ordered - d (n=10) median p99 105.1, p50 60.4, behind 3941, cmd p99 -22.0, page p99 - -> (no screen: diagnostic); per-seed legs straddle a threshold
90% bootstrap CI of median paired gap: p99 [-43, 477], behind [2356, 4384]; seeds where r-ordered has the worse p99: 6 of 10
per seed p99: 0:-3, 1:477, 2:-43, 3:823, 4:-305, 5:147, 6:386, 7:63, 8:-200, 9:1386
per seed behind: 0:5736, 1:4527, 2:2207, 3:4493, 4:2505, 5:3810, 6:1341, 7:4241, 8:964, 9:4072
per seed cmd p99: 0:-33, 1:93, 2:11, 3:-784, 4:-11, 5:-404, 6:346, 7:-238, 8:-35, 9:975

## phone / revack: d-hist - d (n=10) median p99 -736.3, p50 -5.8, behind -3976, cmd p99 -57.1, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1087, -518], behind [-5042, -2870]; seeds where d-hist has the worse p99: 0 of 10
per seed p99: 0:-783, 1:-518, 2:-1068, 3:-335, 4:-1314, 5:-566, 6:-469, 7:-1227, 8:-1106, 9:-690
per seed behind: 0:-2258, 1:-3375, 2:-7563, 3:-4101, 4:-5042, 5:-2870, 6:-4758, 7:-2452, 8:-5361, 9:-3851
per seed cmd p99: 0:26, 1:33, 2:14, 3:-780, 4:-71, 5:-576, 6:-478, 7:-331, 8:-43, 9:40

## phone / revack: r-new - r (n=10) median p99 -871.3, p50 -14.6, behind -5186, cmd p99 -263.2, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1226, -588], behind [-5484, -4333]; seeds where r-new has the worse p99: 0 of 10
per seed p99: 0:-595, 1:-441, 2:-826, 3:-581, 4:-1226, 5:-1291, 6:-588, 7:-1088, 8:-917, 9:-1319
per seed behind: 0:-3718, 1:-2123, 2:-6562, 3:-4922, 4:-4974, 5:-5484, 6:-4333, 7:-5474, 8:-6573, 9:-5399
per seed cmd p99: 0:-643, 1:-294, 2:-257, 3:-127, 4:-270, 5:-660, 6:511, 7:447, 8:-444, 9:474

## phone / revack: d-new - d (n=10) median p99 -828.4, p50 -9.5, behind -4193, cmd p99 -19.5, page p99 - -> (no screen: diagnostic)
90% bootstrap CI of median paired gap: p99 [-1070, -615], behind [-4853, -3111]; seeds where d-new has the worse p99: 0 of 10
per seed p99: 0:-747, 1:-464, 2:-1087, 3:-729, 4:-1296, 5:-910, 6:-425, 7:-1060, 8:-1070, 9:-615
per seed behind: 0:-2039, 1:-3111, 2:-5927, 3:-4853, 4:-4215, 5:-4264, 6:-4172, 7:-2352, 8:-6256, 9:-3266
per seed cmd p99: 0:17, 1:-447, 2:482, 3:-677, 4:-230, 5:-256, 6:-7, 7:196, 8:-32, 9:76

