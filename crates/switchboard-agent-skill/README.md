# switchboard-agent-skill

The skills in `agent-skills/`, compiled in, and their place in the programs that a person opens:
Claude, Codex, Antigravity and Cursor. It tells what stands there, puts it in, brings it up to
date and takes it out.

- Every folder in `agent-skills/` is a skill. Each of its files has a line in
  `src/skill_texts.rs`; a test fails when one is missing.
- Each file that we write ends with a line that has the digest of the text before it. A file
  whose line does not fit is the person's. It is never replaced and never removed.
- A skill folder with anything of the person's in it is left whole, and is reported.

It knows no Router, no network and no clock. `agent-collaboration skill` is its command, the
Host puts the skills in at its start, and `codex-router doctor` shows the status.
