# x7 search overlap: what is lost if only messages are indexed (S1)

One bounded measurement. It answers: when a tool touched a file or ran a command, is that file or command also named
in a message of the same session? Numbers only. No session text, paths, commands or sampled words are recorded.

## Commands

```sh
W=$TMPDIR/agents/work/2026-12-session-store-spike/x7-search-overlap
cd "$W"
node <evidence>/tiered-store-prototype/reshape-to-events.mjs "$PWD"   # writes events/<kind>-<n>.jsonl
node <evidence>/search-scope/measure-overlap.mjs events               # this measurement; prints numbers and tool names
```

The `events/` folder was deleted afterwards. Run on 2026-12-02. The script runs in about 3 s.

## Input and sanity checks

| Kind | Sessions | Events | Tool calls | Message items (user + reply) | Message bytes |
|---|---|---|---|---|---|
| Claude | 33 | 18,790 | 9,189 | 2,383 | 1,625,317 |
| Codex | 22 | 9,505 | 4,512 | 1,306 | 6,358,000 |
| Cursor | 40 | 7,852 | 6,278 | 1,574 | 1,292,696 |
| All | 95 | 36,147 | 19,979 | 5,263 | 9,276,013 |

- Against `NOTES.md` (90 sessions; tool calls Claude 8,330, Codex 4,327, Cursor 6,278): the generator now picks 95
  sessions (Claude 33 vs 32, Codex 22 vs 18) and 36,147 events (vs 34,649), because the logs on disk changed.
  Cursor is identical. Claude has 859 more tool calls (+10%), Codex 185 more (+4%).
- Negative control: each path and each command (first 200 characters) with a random suffix appended was searched in
  the same session's message text. Found 0 of 2,169 paths and 0 of 12,737 commands. The matcher can fail.
- Positive control: a 30-character slice from the middle of each session's message text was found in 95 of 95
  sessions.
- Every event is `state: finished`. No tool input was replaced by the generator's `tooLarge` marker.

## Rules used

- Message text = the session's `user_message` and `agent_message` texts, joined. Not `agent_thought`. Lowercased.
  All matching is a case-insensitive substring test.
- "Asked" text = the S2 rule from `NOTES.md`, unchanged (`body.input.raw`, the 12 listed fields, 2,048-byte cap).
  For C, Q is the S2 indexed text `name + " " + asked`, so tool names count as Q tokens.
- Output text = `body.output.text` (the generator already cut it to 48 KiB head + 16 KiB tail above 64 KiB).
- A path is "changed" if any changing tool (Claude `Edit`/`Write`/`NotebookEdit`, Cursor `StrReplace`/`Write`/`Delete`)
  touched it in that session; else "read" if a `Read` tool touched it; else "other" (Cursor `Grep` path,
  `ReadLints` paths, `SetActiveBranch` path; often a folder).

## A. Files touched by tools

| Kind | (session, path) pairs | Sessions with pairs | A1 full path in messages | (extra) last two segments | A2 basename in messages | A3 sessions with an unmentioned basename |
|---|---|---|---|---|---|---|
| Claude | 498 | 29 | 22 (4.4%) | 89 (17.9%) | 183 (36.7%) | 24 of 29 (82.8%) |
| Codex | no path field | - | - | - | - | - |
| Cursor | 1,671 | 40 | 320 (19.2%) | 613 (36.7%) | 920 (55.1%) | 38 of 40 (95.0%) |
| All | 2,169 | 69 | 342 (15.8%) | 702 (32.4%) | 1,103 (50.9%) | 62 of 69 (89.9%) |

A2 split by what the tool did:

| Kind | Changed | Read only | Other (search, folder) |
|---|---|---|---|
| Claude | 144 of 290 (49.7%) | 39 of 208 (18.8%) | none |
| Cursor | 145 of 286 (50.7%) | 510 of 1,020 (50.0%) | 265 of 365 (72.6%) |
| All | 289 of 576 (50.2%) | 549 of 1,228 (44.7%) | 265 of 365 (72.6%) |

Codex: 3,891 `exec` calls carry a plain script string with no path field. No paths were guessed from it.
No pair had an empty or `.`-style basename.

## B. Shell commands

| Kind | (session, command) pairs | B1 first 200 chars in messages | B2 first 40 chars in messages | Commands under 40 chars |
|---|---|---|---|---|
| Claude | 8,039 | 0 (0.0%) | 1,828 (22.7%) | 11 |
| Codex (`exec` script) | 3,778 | 0 (0.0%) | 0 (0.0%) | 0 |
| Cursor | 920 | 17 (1.8%) | 51 (5.5%) | 61 |
| All | 12,737 | 17 (0.1%) | 1,879 (14.8%) | 72 |

B2 is inflated by shared prefixes. Only 2,344 distinct 40-character prefixes exist across Claude's 8,039 pairs
(summed per session). The most common prefix covers 2,426 Claude commands. In Codex, 3,891 scripts have only 289
distinct prefixes. Restricted to pairs whose 40-character prefix is unique in its session:

| Kind | Pairs with a unique prefix | First 40 chars in messages |
|---|---|---|
| Claude | 1,872 | 1 (0.1%) |
| Codex | 165 | 0 (0.0%) |
| Cursor | 595 | 21 (3.5%) |
| All | 2,632 | 22 (0.8%) |

## C. Words only in tool text (distinct tokens per session, summed)

Tokens: lowercase, split on anything that is not a letter, digit or underscore, 4 or more characters, at least one
letter.

| Kind | M (messages) | Q \ M (only if "asked" indexed) | O \ (M ∪ Q) (only if output indexed) | M ∪ Q ∪ O |
|---|---|---|---|---|
| Claude | 24,342 (18.2%) | 16,292 (12.2%) | 92,976 (69.6%) | 133,610 |
| Codex | 71,067 (58.4%) | 8,588 (7.1%) | 42,077 (34.6%) | 121,732 |
| Cursor | 30,465 (87.9%) | 4,191 (12.1%) | 0 (0.0%) | 34,656 |
| All | 125,874 (43.4%) | 29,071 (10.0%) | 135,053 (46.6%) | 289,998 |

## D. Prose sent to someone else

| Group | Tool name | Kind | Calls | Prose bytes | Indexed by S2? |
|---|---|---|---|---|---|
| (i) agent to agent | `SendMessage` (`message`/`content`, deduplicated) | Claude | 9 | 5,799 | no |
| (i) agent to agent | `mcp__agent-router__message_send` (`message.text`) | Claude | 26 | 55,674 | no |
| (i) agent to agent | `SubagentHandback` (`message`) | Claude | 24 | 103,066 | no |
| (i) agent to agent | `send_message` | Codex | 0 | 0 | - |
| (ii) sub-agent prompt | `Agent` (`prompt`) | Claude | 73 | 94,011 | no |
| (ii) sub-agent prompt | `Task` (`prompt`) | Cursor | 18 | 39,373 | no |
| (ii) sub-agent prompt | `CallDynamicTool` with toolName `Task` (`arguments.prompt`) | Cursor | 12 | 25,078 | no |
| (iii) agent-collaboration shell send/prompt/post | `Bash` | Claude | 183 | 477,099 | yes, first 2,048 B |
| (iii) agent-collaboration shell send/prompt/post | `Shell` | Cursor | 1 | 103 | yes |

- (iii): 105 of the 184 matching commands (all Claude) are over 2,048 bytes, so S2 cuts their tail.
- Totals not indexed by S2: (i) 59 calls, 164,539 B; (ii) 103 calls, 158,462 B.
- Codex in this sample has no `send_message` call, and no `exec` script contains `send_message` or `spawn_agent`.
- Claude has no `Task` call in this sample (only `Agent`).

## What this shows

- With S1 only, most sessions that touched files have at least one touched file whose name never appears in a
  message (62 of 69, 89.9%). About half of all touched (session, path) pairs have no basename match in messages.
- Read-only files are less often named in Claude messages (18.8%) than changed files (49.7%).
- Commands are almost never repeated verbatim in messages. Past the shared prefix, about 1% match. Searching for a
  command you ran needs the "asked" index (S2).
- S2 adds about 10% new distinct words over S1. Output (S3) adds about 47% more in total, mostly in Claude and Codex.
- Agent-to-agent prose sent through dedicated tools (about 323 KB in 162 calls) is invisible to both S1 and S2.

## What this does not show

- Basename matching over-counts. Common names (for example a generic file name) match unrelated mentions.
- Full-path matching under-counts. Messages often use repository-relative paths or links; tool paths are absolute.
- Presence in a message does not mean a person would search for it, or find the session by it.
- Message text includes harness-injected user items (instruction files, environment context, command stdout
  wrappers); these were not separated. Codex user items are 6,131,044 B of its 6,358,000 B of message text, and 167
  of its 498 user items are over 10 KiB (5,122,036 B), which looks injected rather than typed. Claude has 16 such
  items (267,635 B), Cursor 16 (290,377 B). This inflates M and the A/B matches, most in Codex.
- Codex edits and reads happen inside `exec` scripts. No path field exists, so Codex has no A numbers.
- Codex B compares whole code-mode scripts, not the shell command inside them. Its 0% is a lower bound.
- Cursor tool calls have no output, so Cursor O is empty.
- Output is the generator's cut copy (64 KiB max per call), so O under-counts for very large outputs.
- Claude tool calls whose result never arrived are not in the events (the generator emits on result).
- Tokens are a word-level proxy for FTS terms. The FTS tokenizer and stemming differ.
- One machine, one sample of 95 sessions picked by size. No Antigravity logs.
