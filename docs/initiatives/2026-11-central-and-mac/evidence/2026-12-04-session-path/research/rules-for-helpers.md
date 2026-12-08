# Common rules for every research lane (4 December)

You gather evidence. You do not design the system or recommend a design; the Lead does that. Report what each source or run shows, what it costs, and what you could not confirm.

## The problem the evidence serves
An AI coding agent runs on one computer (the session machine). A person watches and drives it from another computer in a terminal app that embeds the OpenCode terminal client. The person wants it to feel as if the agent ran on their own computer: updates appear as they happen, opening and scrolling never wait, what they type shows at once, and a dropped link heals without the screen restarting. Between the two computers we control everything: a layer inside the terminal app, a local process on the person's computer, a QUIC connection, a process on the session machine, and the service there that owns sessions. The only fixed things are the OpenCode client at one end and that service's boundary at the other.

## Rules
- Read-only everywhere except your own output folder (named in your brief) and a scratch folder you create under `/private/tmp/claude-501/research-2026-12-04/<your lane>/`. No edits to any repository file, no git command that changes state (no fetch, checkout, commit, stash).
- Privacy: never put a person's name, an email address, a project or repository name from this machine, a local path, or any session content into a web query, a URL, or a request to any outside service. Use generic technical terms only.
- Every claim carries one label: OBSERVED (you ran it or read the code yourself; give `file:line` or the command and output), SOURCE (a primary source says so; give the URL and a short verbatim quote), INFERRED (your reasoning; say from what), or UNRESOLVED. A claim the Lead could build on needs a primary anchor: the paper, the official docs, the source code, or the builders' own engineering write-up. A blog summary by a third party is a lead, not an anchor; say so when that is all you found.
- Record searches that found nothing, with the query text.
- Separate what a source proposes or advertises from what it shows was measured.
- If you run anything, write down before the run what result would mean what, use made-up content only, and say how many times it ran and under what conditions. The machine is shared and busy.
- Write your full report to `REPORT.md` in your output folder, conclusions first per question, then the evidence table, then gaps. Keep bulky logs in files beside it. Your final message must be an explicit completion message with the report path, a summary of at most 25 lines, and the list of what you could not establish. Do not stop silently.
