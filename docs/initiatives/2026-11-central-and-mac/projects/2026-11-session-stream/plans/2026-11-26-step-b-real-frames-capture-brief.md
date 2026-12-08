# Capture brief · what Claude and Cursor really send for a shell command and a file edit

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 26 November 2026, 23:08 EST. Deliverable: session-stream DEL-12 (step B). An observation job. Nothing in the product changes.

## Why

Step B makes each agent fill the typed item: the command, its output and exit code; the file's path and its change. The source reading (`../evidence/2026-11-26-step-b-evidence.md`, section 2) established where Claude's open ACP adapter puts each of these, from its source. **For Cursor nothing is established**, and for Claude nothing has been seen on the wire. A mapping written from a guess is how detail gets dropped a second time. I need the frames themselves before the build piece is written.

## Role

You observe. Load the repository's verification skill (`verify-codex-router`) first and follow its rules for a declared debug target. No product file changes; no Python; your worktree's normal `target` only (never a new build folder); run every built executable through the signing runner.

## Limits that hold without exception

- **A debug Router only**, with its own debug state. Never the production Router: do not stop, restart, replace or attach to it.
- **Models:** Claude only on `claude-haiku-5-5`; Cursor only on Grok. Model traffic goes through the debug Router's proxy.
- **No sign-in.** If the debug Router has no usable account for an agent, or anything asks for a password, a passkey, a second factor or a browser approval, **stop for that agent and report it**. Do not copy a credential from anywhere.
- Never print a secret, a credential path or an account identifier. Do not read agent transcripts or anything under the home folder's `.codex*` or `.codex-router*` directories.
- Work in a throwaway folder made for this run, inside your worktree's `tmp/`. The agent may only touch files there.

## What to capture

Use the recorder this repository already has (`verification/observations/providers/acp/acp-stdio-recorder.mjs`) or the journey observation beside it, whichever records the raw ACP frames between the Router and the agent program. Say which you used and why.

For **Claude through ACP** and **Cursor through ACP**, each in a fresh session, three prompts, one turn each:

1. "Run exactly this shell command and tell me its output: `printf 'alpha\nbeta\n'`"
2. "Run exactly this shell command and tell me its exit code: `sh -c 'echo to-stderr 1>&2; exit 3'`"
3. "Create the file `notes.txt` containing the two lines `one` and `two`, then change `two` to `three`."

If the agent asks for permission, allow that one request (this request only) and record the permission frame too.

## What to report

One Markdown file under `tmp/2026-11-26-step-b-frames/` in your worktree, and the raw frames beside it (not tracked, not sent anywhere). In the report, for each agent and each prompt:

- every `session/update` frame for a tool call, in order: the first report and each update, with **the complete set of keys present** at every level (`toolCallId`, `title`, `kind`, `status`, `content` entries by type, `locations`, `rawInput`, `rawOutput`, `_meta` and its keys);
- **where each of these actually is, by exact JSON path, or "absent":** the command text; the working folder; the output (and whether standard error is separate); the exit code; the file path; the old text and the new text; a line number;
- which fields arrive on the first report and which only on a later update; whether an update repeats earlier fields or sends only what changed;
- the sizes in bytes of the largest `rawInput`, `rawOutput` and `content` seen;
- the message ids and tool call ids: their form, and whether any id is reused across the three turns or between a message and a tool call;
- the agent program's name and version as it reports them at `initialize`, and the capabilities the Router offered.

Quote the frames with the folder path replaced by `<work>` and any id that names a real account, machine or session replaced by `<id>`. The three prompts are yours, so their text may stay.

Then one table: for each of the eight things (command, working folder, output, standard error, exit code, path, old and new text, line), Claude's path, Cursor's path, and whether the two agree.

## Stop and tell the Lead when

- An agent cannot be started on the debug Router without a sign-in or an owner act.
- The recorder cannot see raw frames for an agent without changing product code.
- Anything would touch the production Router or a main account.

## Checks before you send

1. For each agent, one frame you quote is found again in the raw capture by its `toolCallId`.
2. The report names the commit the debug Router was built from and the two agent versions.
3. Nothing in the report matches a home path, an email address or a token-shaped string (search it and say what you searched for).

One message to the Lead with the file's path, which agents were captured and which stopped, and the eight-row table.

## The owner's word, and what it changes · 27 November 2026, 05:28 EST

This brief was first sent on 26 November without the owner having been asked, which his rule then required; nothing ran. He has now answered, in his words with spelling fixed: "You can always run any Luna, Haiku, Grok 4.6 low or agy Gemini Hydrogen. Use debug logins if possible or give me commands to log in. Yeah, right now it uses Cursor global." So the run is allowed, and these lines replace the ones above where they differ:

- **Models:** Claude on `claude-haiku-5-5`; Cursor on Grok 4.6 at low effort. Nothing else. Read the model back from the session before the first prompt and stop if it is anything else.
- **Claude's route:** through the debug Router's proxy, on the debug Router's own Claude account. A debug Router is running on this Mac today (its `serve` and `host` processes, proxy port 18787, started 26 November 13:27). Do not stop, restart or reconfigure it. Start your own provider-only debug Host beside it as the runbook says (`verification/observations/providers/acp/acp-tool-frame-capture.md`, on main since pull request 462), pointed at that proxy. Whether that proxy has an enabled Claude account you learn only through the product's own command (`account list` with the debug root), reporting yes or no and never a label, an address or a file. **If it has none, stop the Claude arm and send me that fact; the owner is given the login command, nobody signs in for him.**
- **Cursor's route, corrected:** the sentence above that says model traffic goes through the debug Router's proxy is wrong for Cursor. The Router gives Cursor no proxy setting; Cursor uses its own service and the login it already has on this Mac, and the owner knows and allows it for this run. Use that login as it is. Do not run Cursor's login or logout, and do not print its account. Record in the report, as an observation and not an assumption, whatever the run shows about where Cursor's traffic went (at least: that no request for it appeared at the debug proxy).
- **Capture:** Claude through the recorder preload; Cursor through the stdio relay (`acp-stdio-capture.ts`), each into a fresh owner-private directory under your worktree's `tmp/`. Then the report generator (`acp-tool-frame-report.ts`).
- **Permissions:** the Host in this build refuses interactive approvals except its in-folder allow-once. Keep the three prompts inside the throwaway folder so they qualify; if an agent asks for something the Host refuses, record the refusal frame and go on. Do not widen any setting to get past it.
- Everything else in "Limits that hold without exception" stands: debug only, never production, no sign-in, no secrets printed, no transcripts, no files under the home folder's `.codex*` or `.codex-router*` opened by you.
