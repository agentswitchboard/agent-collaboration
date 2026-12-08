# x1: frame size for independently readable zstd frames, 2 December 2026

Numbers only. No session text was printed or kept. Raw output: `run1.txt` (record run), `run2.txt`, `run3.txt` (timing reruns), `results*.json`.

## Commands

```
W=$TMPDIR/agents/work/2026-12-session-store-spike/x1-frames
cp ../inputs/reshape-and-measure.mjs $W/frame-size.mjs      # then edited: dictionary code removed, framing added
node frame-size.mjs $W                                       # record run: A/B (5 decompress passes) + C
PASSES=11 SKIP_C=1 TAG=rerun1 node frame-size.mjs $W         # timing rerun 1
PASSES=11 SKIP_C=1 TAG=rerun2 node frame-size.mjs $W         # timing rerun 2, adds min-of-passes stat
# D
cargo new seekable-check; cargo add zeekstd@=0.6.3
CC=/usr/bin/clang CXX=/usr/bin/clang++ AR=/usr/bin/ar CPPFLAGS= LDFLAGS= cargo build --release   # shell CC points at a missing Homebrew llvm
PICK=1 node frame-size.mjs $W --dump-session codex           # largest Codex session, 64 KiB frames, one file per frame (deleted after)
seekable-check/target/release/seekable-check $W/d-frames $W/d-session.zst
cat d-frames/* | shasum -a 256 ; zstd -dc d-session.zst | shasum -a 256 ; zstd -l d-session.zst
```

`normalise`, `sample`, `walk`, `z` are unchanged from the input script. All sampled sessions are used (no even/odd split; no dictionary). Index entry = 16 bytes per frame. Frame = consecutive turns; policy T closes the frame at the first turn boundary where accumulated raw >= T. Decompress timing: Node `zlib.zstdDecompressSync`, one warm-up pass, then N passes timing every frame with `process.hrtime.bigint()`; reported p50/p99 = median across passes of each pass's p50/p99.

## Machine and caveats

- Apple M4 Max, 16 cores, 64 GB; Node 26.11.1 (bundled zstd 1.5.7); zstd CLI 1.5.7; cargo 1.98.1.
- Machine was heavily shared: load average 6.7 before, 14.6 at start, 39.7 peak during the record run, 29-38 during reruns (56 logged-in sessions). Decompress p99 values in the 5-12 ms range are stall-dominated (see min-of-passes column).
- With 18-112 frames per kind at T >= 256 KiB, p99 is the slowest one or two frames, so one stall decides it.
- The sampler reads live logs: Claude had 32 sessions in the record run and 33 in the reruns (a live log crossed the size floor). Ratios shift by about 0.05x between runs because of this.
- Compression time in C is Node sync calls, one per frame, single thread.

## A/B: framing policies, level 3 (record run, 5 passes)

Ratio = raw / (compressed + 16 B per frame). "of whole" = ratio / whole-session ratio. Sizes in bytes. Decode times in ms.

| Kind | Policy | Ratio | of whole | Frames | Raw p50 | Raw p99 | Raw max | Decode p50 | Decode p99 |
|---|---|---|---|---|---|---|---|---|---|
| claude (32 sess, 17,380 ev, 33.8 MiB) | per turn | 3.62x | 0.815 | 712 | 18,767 | 516,389 | 1,611,025 | 0.019 | 0.388 |
| | 16 KiB | 3.69x | 0.831 | 430 | 41,254 | 617,134 | 1,612,863 | 0.036 | 0.498 |
| | 64 KiB | 3.83x | 0.862 | 239 | 94,316 | 826,461 | 1,612,863 | 0.077 | 0.586 |
| | 256 KiB | 4.05x | 0.911 | 109 | 295,053 | 871,564 | 1,612,863 | 0.193 | 1.188 |
| | 1 MiB | 4.28x | 0.963 | 50 | 732,726 | 1,612,863 | 1,612,863 | 0.498 | 8.595 |
| | 4 MiB | 4.42x | 0.994 | 35 | 519,377 | 4,518,843 | 4,518,843 | 0.347 | 9.764 |
| | whole session | 4.44x | 1.000 | 32 | 513,223 | 16,203,989 | 16,203,989 | 0.330 | 18.172 |
| codex (18 sess, 8,927 ev, 28.3 MiB) | per turn | 4.08x | 0.781 | 486 | 11,765 | 833,090 | 1,393,025 | 0.012 | 0.585 |
| | 16 KiB | 4.23x | 0.810 | 274 | 37,717 | 1,221,652 | 1,393,025 | 0.030 | 0.705 |
| | 64 KiB | 4.43x | 0.848 | 154 | 92,657 | 1,343,086 | 1,442,331 | 0.062 | 0.956 |
| | 256 KiB | 4.71x | 0.9004 | 74 | 309,297 | 1,442,331 | 1,442,331 | 0.191 | 6.334 |
| | 1 MiB | 5.00x | 0.957 | 35 | 1,052,477 | 1,970,125 | 1,970,125 | 0.517 | 8.705 |
| | 4 MiB | 5.17x | 0.989 | 22 | 580,234 | 5,000,865 | 5,000,865 | 0.354 | 9.185 |
| | whole session | 5.23x | 1.000 | 18 | 381,324 | 18,382,477 | 18,382,477 | 0.232 | 10.955 |
| cursor (40 sess, 7,852 ev, 5.1 MiB) | per turn | 3.40x | 0.756 | 489 | 4,596 | 73,641 | 87,096 | 0.006 | 0.044 |
| | 16 KiB | 3.73x | 0.831 | 180 | 23,277 | 85,193 | 97,551 | 0.019 | 0.061 |
| | 64 KiB | 4.06x | 0.904 | 82 | 67,371 | 133,231 | 133,231 | 0.040 | 0.115 |
| | 256 KiB | 4.35x | 0.967 | 47 | 72,653 | 283,017 | 283,017 | 0.049 | 0.201 |
| | 1 MiB | 4.49x | 1.000 | 40 | 68,640 | 952,995 | 952,995 | 0.043 | 0.497 |
| | 4 MiB | 4.49x | 1.000 | 40 | 68,640 | 952,995 | 952,995 | 0.040 | 0.484 |
| | whole session | 4.49x | 1.000 | 40 | 68,640 | 952,995 | 952,995 | 0.039 | 0.484 |

### Decode p99 stability (ms) across the three runs, plus stall-free cost

"Min of passes" = for each frame the fastest of 11 passes, then p99 over frames (rerun 2). It approximates decode work without scheduler or GC stalls. It is supplementary and not used by the rule.

| Kind | Policy | Record run (median of 5) | Rerun 1 (median of 11) | Rerun 2 (median of 11) | Rerun 2 min of passes p99 |
|---|---|---|---|---|---|
| claude | 64 KiB | 0.586 | 7.293 | 0.544 | 0.490 |
| claude | 256 KiB | 1.188 | 1.050 | 1.063 | 0.497 |
| claude | 1 MiB | 8.595 | 8.672 | 8.290 | 1.008 |
| claude | 4 MiB | 9.764 | 12.509 | 10.088 | 2.715 |
| claude | whole | 18.172 | 10.146 | 10.880 | 9.751 |
| codex | 64 KiB | 0.956 | 0.949 | 0.925 | 0.670 |
| codex | 256 KiB | 6.334 | 7.571 | 5.464 | 0.914 |
| codex | 1 MiB | 8.705 | 6.587 | 7.832 | 0.978 |
| codex | 4 MiB | 9.185 | 7.516 | 7.809 | 2.626 |
| codex | whole | 10.955 | 10.620 | 10.879 | 10.110 |
| cursor | 256 KiB | 0.201 | 0.174 | 0.170 | 0.157 |
| cursor | 1 MiB+ | 0.497 | 0.491 | 0.509 | 0.468 |

Per-pass p99 in the record run swung from 0.93 to 7.96 ms for codex 256 KiB and from 0.97 to 9.51 ms for codex 1 MiB.

## C: level sweep for T = 256 KiB and 1 MiB (record run)

Ratio includes 16 B per frame. MB/s = raw MB / total compress time (median of 3 passes), Node sync, single thread, loaded machine.

| Kind | T | L3 ratio | L3 MB/s | L9 ratio | L9 MB/s | L19 ratio | L19 MB/s |
|---|---|---|---|---|---|---|---|
| claude | 256 KiB | 4.05x | 453 | 4.47x | 118 | 4.77x | 3 |
| claude | 1 MiB | 4.28x | 434 | 4.82x | 108 | 5.21x | 4 |
| codex | 256 KiB | 4.71x | 469 | 5.25x | 38* | 5.63x | 4 |
| codex | 1 MiB | 5.00x | 520 | 5.68x | 128 | 6.17x | 3 |
| cursor | 256 KiB | 4.35x | 560 | 4.73x | 127 | 4.95x | 3 |
| cursor | 1 MiB | 4.49x | 488 | 4.93x | 119 | 5.18x | 5 |

*Outlier, almost certainly load; the other L9 cells are 108-128 MB/s.

## D: Zstandard Seekable Format

- zstd CLI 1.5.7: `zstd --help` has no seekable option (only `--rsyncable`, `-B`, `--target-compressed-block-size`). The CLI cannot write the seekable format and cannot seek in one. It does read one end to end, because the format is ordinary zstd frames plus a trailing skippable frame.
- `zeekstd` 0.6.3 (crates.io): works. Built a 60-line Rust program (`seekable-check/src/main.rs`) that writes caller-cut frames with `Encoder::compress` + `end_frame` (policy `FrameSizePolicy::Uncompressed(1 GiB)`, so only explicit cuts make frames), then `finish()` writes the seek table.
- Result on the largest Codex session cut at 64 KiB: 63 frames, 18,382,477 raw bytes, 3,906,100-byte seekable file. `Decoder` with `set_lower_frame(31)` / `set_upper_frame(31)` returned 166,143 bytes, equal to the original frame, after reading 33,637 compressed bytes (exactly that frame's compressed size) in 151 us. The file has 63 frames plus 1 skippable seek-table frame (`zstd -l`). `zstd -dc` of the whole file matches the concatenated frames (SHA-256 prefix equal).
- Gotcha: calling `end_frame()` after the last frame and then `finish()` adds an empty frame (first attempt showed 6 frames for 5 inputs). Leave the last frame for `finish()` to close.
- Effort: about 5 minutes. Only blocker was the shell's `CC` pointing at a missing Homebrew clang; overriding `CC`/`CPPFLAGS`/`LDFLAGS` for the one build fixed it. Build output (`target/`) was deleted; rebuild with the command above.

## Deciding rule, applied

Rule (written before the run): smallest T whose level-3 ratio is within 10% of whole-session level 3 for at least two of three kinds, AND whose p99 single-frame decode time is under 5 ms.

Ratio clause (record run, ratio / whole): 16 KiB 0/3; 64 KiB 1/3 (cursor 0.904; claude 0.862, codex 0.848); 256 KiB 3/3 (0.911, 0.9004, 0.967; codex is on the line, but 2/3 holds without it); 1 MiB and up 3/3.

Timing clause at 256 KiB (record run): claude 1.19 ms, codex 6.33 ms, cursor 0.20 ms. At 1 MiB: 8.60, 8.71, 0.50. At 4 MiB: 9.76, 9.19, 0.48.

- Strict reading (p99 under 5 ms for every kind): no policy qualifies. Closest is 256 KiB, which fails only on codex (6.33 ms record, 7.57 and 5.46 in reruns).
- Reading where both clauses must hold in the same two or more kinds: 256 KiB qualifies (claude and cursor).
- The codex 256 KiB failure is one 1.44 MB frame (a single turn) taking 5-8 ms in most passes. The same frame's fastest pass is 0.91 ms. That points to Node allocation/GC or scheduler stalls on a loaded machine rather than zstd decode work. This measurement cannot separate the two.

## Not covered

- Decoding from a Rust reader (the Router's language) or with a reused decompression context; all B timings are Node `zstdDecompressSync`, which allocates output per call.
- Timings on an idle machine.
- Read amplification measured as bytes, beyond the frame raw-size distribution: a one-event read decompresses the whole frame. Its upper bound is set by the largest single turn (about 1.6 MB), not by T.
- Frames that split inside a turn (capping frame size at T regardless of turn boundaries).
- Dictionaries combined with frames (not requested).
- Append cost: re-framing the open tail frame as events arrive, and when a frame is sealed.
- Seekable-format reading over a network or object store (D read a local file).
- Antigravity sessions; Cursor logs have no tool results (same limits as the earlier README).
- Same sample as the input script: up to 40 files per kind, evenly spread by size, more than 20 events; Claude count drifted 32 to 33 between runs.
