# Approvals

**What a person can do:** let sessions work, get asked when a session needs permission, answer, and have exactly that happen.

```sh
node verification/observations/features/run.ts approvals --target "$TARGET" --evidence "$EVIDENCE"
```

## Codex

Router starts every Codex session with `auto_review`. Codex has no asking mode. The check uses `auto` with `write-restricted` access and requests an escalated `touch` of a uniquely named file in the target folder. Codex can approve that write without asking the caller, even with this access level; if Codex Guardian denies it, Router escalates a `Codex auto-review denied: ...` request with one-request allow and decline options that persists past turn completion (`T-0357`).

Any matching non-Guardian caller request (or a Guardian-prefixed request lacking both `ThisRequest` allow and decline options) is declined if the turn is still running and fails the check with its ID. If a valid Guardian-denial escalation arrives during the turn or is waiting immediately after turn completion, the check declines it (`Keep denied`) so no stale approval remains waiting, verifies the denied file was not created, and records the request ID. When no caller request arrives, either file outcome is allowed and recorded alongside zero caller requests, then the session closes and the marker is removed.

When the target provides a `questionTool`, as preview does, a second session calls that tool with a unique mark. The caller answers only the waiting question containing that mark, using the IDs offered for the configured choice. Check that the answer reaches the session in its reply and the session closes. A target without this tool exercises only the escalated write.

## Claude, Antigravity and Cursor

Each program starts in its asking mode. It is told to create one file with a name that exists nowhere else. The check answers only a request that names this file. It allows the first one and declines the second, each for that one time.

| Check | It passes when |
| --- | --- |
| its request reaches this chat and can be allowed | the request is in the caller's list, and its answer is saved |
| then the command runs | the file exists |
| its request reaches this chat and can be declined | as above |
| then the command does not run | the file does not exist |
| each session can be closed | the close is accepted |

The checks do not cover an answer on the website, a request passed on to a person or a caller that is asleep. For the website, use the approvals check of the Switchboard repository's `verify-auth` skill.
