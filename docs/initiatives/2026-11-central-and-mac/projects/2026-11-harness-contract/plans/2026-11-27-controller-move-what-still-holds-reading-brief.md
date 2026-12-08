# Reading brief · the controller's move: what still holds the mixed files, at today's main

Written 10:31 EST, 27 November 2026, by the Mac Lead. A measurement, not a build. You change no product file and push nothing.

## Why

Last night's measurement (`evidence/2026-11-26-controller-move/body-measure/what-holds-the-mixed-files.md`, at `f12b3f853`) found 17 mixed product files in the Host with 458 items, 304 that would move as they are and 154 held, and 129 items of `acp-client-runtime` used in about 450 places. Two pull requests have landed since and removed most of what it counted: 459 (the supervisor's own failure cause; ACP's error left the controller's code) and 460 (seven small types moved to neutral homes). I need the same measurement at `origin/main` `874324e015fe7d3de16a137baea6ecee1f1ab760` before I plan the split of the mixed files and the task loop's move.

## What to measure

Use the scripts that made last night's numbers (`body-measure/measure.ts`, `refine-mixed.ts`, `file-classes.ts`, with their check scripts), on a fresh index of today's main, with the same file classes. If a file has been added, removed or renamed since, say which class you gave it and why. Build nothing in a new build folder: the worktree's ordinary `target`, `CC=/usr/bin/clang CXX=/usr/bin/clang++`.

## What to send back: two files

**1. A summary I can read in full, at most 200 lines**, `evidence/2026-11-27-controller-move/what-still-holds.md` in the design tree (write it there; commit nothing):

- The mixed product files today: per file, items, would move, held. Last night's number beside each.
- **Every held product item, one row each** (there should be far fewer than 154): the item, its file and line, and exactly what holds it: the declaring file and item it names that cannot move, or the staying file that names it. Group the rows by holder, largest group first.
- The items of `acp-client-runtime` still used by controller and mixed product code: by declaring file, items and uses, with the using files. The task loop (`session_owner_task.rs`) as its own group: each of its public items and how many product uses each has, by using file.
- The three wrappers and the fixture: does ACP's product build still name no item of the task loop (state the command and its result).
- What you could not resolve, and why.

**2. The full tables**, as last night, in the same folder, for the builder who will work from them.

Say what you checked the numbers against (last night's check scripts, and three rows opened by hand in the code).
