# Check brief · one Cursor ACP session from a login that is not the Mac's global one

From the Lead (claude-local `2352c15e-ca31-4a9c-9d6c-c32d768c9b1b`, Router service `0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89`), 27 November 2026, 06:32 EST. A check on a real program; nothing is built or committed.

## Why

The owner decided this morning (harness D75): Cursor stays on ACP, the Router controls its sign-in, the SDK is not used. He asked: "so cursor acp works with login? try that". He signed in at 06:30 for this check.

## What I established myself (cursor-agent 2026.11.13-eacade1)

- `cursor-agent status`, no settings: logged in (the global login, in the Keychain).
- With `AGENT_CLI_CREDENTIAL_STORE=file`: before his sign-in "Not logged in"; after it "Logged in". The bundled `index.js` puts that store at `<home>/.cursor/auth.json` on macOS (`getAuthFilePath`), so his sign-in created that file in his real home at 06:30, mode 0600. `CURSOR_CONFIG_DIR` and `CURSOR_DATA_DIR` do not move it.
- With `HOME=<an empty private folder>` and the file store: "Not logged in". So the store follows the home folder.
- The program saves any token it is handed (`setAuthentication` on the auth-token path): never pass a key or token without the file or memory store set, or it would be written to the global login.

## Your check

Run `cursor-agent acp` directly over stdio with the recorder that PR 462 merged (`verification/observations/providers/acp/acp-stdio-capture.ts` and `acp-stdio-recorder.mjs`, runbook `acp-tool-frame-capture.md` in the same folder; your worktree is at main `874324e01`), not through a Router Host (the Host starts Cursor with an empty environment today). Environment: your normal environment plus `AGENT_CLI_CREDENTIAL_STORE=file`. A throwaway working folder under your `tmp/`.

1. `initialize`; record the authentication methods offered. `authenticate` with `cursor_login` as the Router does (`crates/acp-provider-adapters/src/cursor_behavior.rs`). Does it succeed without opening a browser?
2. `session/new`. Set the model to Grok 4.6 at low effort and read it back **before any prompt; stop if it is anything else.** That model and effort are the only ones the owner allows.
3. One prompt: run `printf ok` in the shell. Answer the permission request "allow once". Record the tool frames: is the command's output and exit code present this time (the earlier capture through the Host had both shell requests refused)?
4. Close.

## Rules

- Never read, print, copy, move or delete `~/.cursor/auth.json` or anything in the Keychain. Do not run `cursor-agent login` or `logout`. Redact the account name wherever the program prints it.
- No Python. Nothing tracked changes. No new cargo build folder.

## Send

One message to the Lead: for each step, worked or not with the exact error; the offered authentication methods; the model read back; whether shell output and exit code appear, by exact path in the frame; the path of your private recording. Then a line confirming the message shows as delivered.
