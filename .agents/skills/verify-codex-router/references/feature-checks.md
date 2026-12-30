# Running feature checks

```sh
pnpm --dir verification install --frozen-lockfile
node verification/observations/features/run.ts tools sessions --target "$TARGET" --evidence "$EVIDENCE"
```

`--help` lists the features. The run prints a table and writes `report.md` and `report.json` to the evidence folder. It exits with 0 only when every check passed. A check that could not run is shown as "not run" and is not a pass.

Run it from an admitted chat. That chat is the caller: it starts the sessions, their messages arrive in its inbox, and their requests come to it. The checks start real sessions, use a few model turns on each program and close what they started. Tools, Sessions and Approvals each take some minutes, because messages leave at minute marks. Time takes up to twenty.

## The target file

Keep it outside Git; it names your workspace and your Macs. `verification/observations/features/target.ts` is its schema.

```json
{
  "name": "staging",
  "cli": "/absolute/path/to/agent-collaboration",
  "serviceDirectory": "/absolute/path/to/router-root",
  "callerSessionId": "<session id of the admitted chat>",
  "workspaceId": "<workspace>",
  "areaId": "<board area for the run's own threads>",
  "folder": "/absolute/existing/folder",
  "programs": [
    {
      "name": "Claude",
      "endpoint": "claude-local",
      "auto": { "mode": "auto", "model": "<cheap model>" },
      "asking": { "mode": "default", "model": "<cheap model>" }
    }
  ],
  "otherMac": { "machineId": "<machine>", "label": "second Mac", "folder": "/absolute/folder/there" }
}
```

- **The installed Router:** leave out `serviceDirectory` and `callerSessionId`. The caller is the chat you run in.
- **A debug, preview or staging Router:** name both. The Router needs its real agent programs switched on, a person's usual settings, and a chat admitted in it. A Router with its programs off cannot pass any feature but `board` and `upgrade`.
- **Programs** include Claude, Codex, Antigravity and Cursor. Report any omission as a gap. For Claude, Antigravity and Cursor, provide both `auto` and `asking` settings. The approvals check uses their asking mode to allow one command and decline another.
- **Codex** uses `auto` with a model and effort. Preview sets `"mode": "auto"` and omits `asking`. Older targets may still contain `asking`, which Codex ignores. Every Router-started Codex session uses `auto_review`. The [approvals check](feature-approvals.md) requests an escalated write with `write-restricted` access and expects zero caller requests.
- **Optional Codex question tool** adds a person-required question and checks that the caller's answer reaches the session. Include it only where the server is available. Preview configures `"questionTool": {"server":"preview-person-question","tool":"ask_person_choice","choice":"cobalt"}` on its Codex program and installs the fixture in its isolated Codex configuration.
- **`otherMac`:** without it the sessions check reports the other Mac as not run.

## When a check fails

Read the row's "Seen" first, then the session's own record:

```sh
agent-collaboration events observe --endpoint "$ENDPOINT" --session "$SESSION" --attach --stream --timeout-seconds 5
```

Run the failed feature once more, for that program alone. If it fails the same way, it is a finding: report what a person would see and how to make it happen. Never change a check so that a broken feature passes.
