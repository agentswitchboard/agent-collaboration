# Common rules for every transport experiment (4 December)

Read `COMMON.md` in this folder first; it binds you too. In addition:

- You run one experiment and report what you observed. You do not design the system.
- A guard stops helpers writing report files with the file-writing tool. Return your full report as the text of your final message. Code, logs and result data may be written as files in your output folder; do not work around the guard for the report itself.
- Start from the existing harness: notes at `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-03-stream-experiments/transport/NOTES.md`, code in `code/` beside it (quinn 0.11.12, a userland UDP relay that adds delay, loss and a rate cap, a sender, a receiver, `run.py`, `report.py`). Copy it into your scratch folder and extend the copy. Use your own cargo target directory (`CARGO_TARGET_DIR` inside your scratch) because other experiments are building at the same time.
- What the library does by default, with file and line, is in `/Users/shravansunder/code/projects/codex-router.design-central-and-mac/tmp/2026-12-04-research/quic/REPORT.md`. Read it before choosing settings.
- The machine is shared and busy and other experiments run beside yours. So: interleave every treatment with its control in the same series (round-robin), record the 1-minute load average at the start and end of each run, repeat each cell at least five times, and report median, 99th percentile and worst, plus the spread across repeats. Say when a difference is inside the spread.
- "Delay" always means: time from the sender handing a piece to the transport (or from the request being sent) until the receiver has it in the application, measured on one clock in one process where you can, and otherwise with the clock offset stated.
- Made-up content only: numbered filler.
- Write down in your notes, before the first measured run, the predictions listed in your brief and any of your own. Report each as held or failed.
- Stop every process you started (by pid). Do not leave relays running.
- Final message, in this order: what ran and the exact commands; the control result; the result table per condition; each prediction held or failed; anything surprising with the data that shows it; what you could not establish. Do not recommend a design.
