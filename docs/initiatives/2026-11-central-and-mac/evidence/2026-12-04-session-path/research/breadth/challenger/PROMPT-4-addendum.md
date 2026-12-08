Addendum to round 4 from the Lead (18:43 ET): a correction to the brief I gave you. It changes part 3.

I failed to carry two recorded things into BRIEF.md. Both are the owner's, and you were working without them.

1. The session-stream project's decision record, /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/projects/2026-11-session-stream/design-decisions.ts, lines 381-456:
   - D26, owner-decided 2 Dec: the Router saves a numbered event log per session; the readable view and the search index are derived from it in the same save; readers stream it through daemon, gateway and client. His words: "an event-log based system that has materialization for searching ... must allow streaming through daemon, gateway and client (OpenCode TUI) and should be fast."
   - D28, still open with the owner: is a lasting event saved before readers see it, or after.
   - D29, decided by this milestone's Lead on 2 Dec, so open to evidence: while an item is open a reader gets only added text, about ten sends a second, never saved; the finished item is saved whole.
   - D30, owner-decided: one-way flow, only the Router writes; daemon, gateway and client hold nothing not derived from what the Router sent, "unless a measured performance problem requires otherwise".
2. The owner's answers of 4 Dec about 09:00 (work-trail owner-ask row): the Router's session storage is open to redesign ("Yes to 5"); what the client machine keeps is ours to decide ("So up to us to decide 3"), with no ban on session content at the device.

Consequences I have already applied to the page (now preview 11; local file is current):
- Your M7 advice to label device persistence "a proposed change to the fixed boundary" does not match the owner's words. The page now says a device copy, including on disk, is ours to decide, is only ever a copy of what the Router sent, and that nothing measured needs it yet.
- The three ways are not three records. D26 already gives a log (way 3's resume by number) and a derived view (way 1's window). The page says what is really open is narrower: the default a returning device gets, how live text travels, and whether any live text is saved (reopening D29).
- From November's measurements (opened by me): Claude 47 pieces/s, Cursor 363/s, one answer each; a SQLite write per piece about 70 microseconds typical when not forced to the drive and about 5 ms when forced. So saving every piece is under 3% of the one writer per streaming session unforced, and impossible forced at Cursor's rate without grouping.
- What the Router does today, from the code reading at /Users/shravansunder/code/projects/codex-router.design-central-and-mac/docs/initiatives/2026-11-central-and-mac/evidence/2026-12-04-session-path/research/router/REPORT.md: no transcript saved, latest state per item held in memory, the whole item resent at every change, positions that die with the process.

For part 3 (attack my lean), please use this. With D26 given, is there any difference left between way 1 and way 3 beyond the default on return and whether live text is saved? If the honest answer is "no", say so, and say what the candidates really are. Check D26-D30 and the Router report yourself before you rely on my summary of them.
