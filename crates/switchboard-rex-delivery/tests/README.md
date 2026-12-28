# Rex delivery tests

- `tests/integration/worker.rs`: registration, waiting messages and approvals, quiet windows, retries, Router restarts and shutdown through the public ports, with a ManualClock and a deterministic Rex. Hegel draws histories of typed text, focus, status, restarts of Rex and of the Router; no line may be sent unless the program said that it rests and the input line was surely empty or held only our own line. `working_chats.rs`: a working chat hears when its turn ends, one chat for each pane, and Cursor's second look. `saved_panes.rs`: what outlives the Router.
- `tests/integration/live_rex.rs`: the same way through the real Rex, ignored by default. It starts a server of its own in a temporary folder and stops it again. The program in its panes is this test binary under the name `claude` or `cursor`; it draws recorded screens, reports a status as the real ones do, and keeps the bytes it gets. It never speaks to the server of the person who runs it. It needs Rex 1.0.2 or later (API revision 41):

      cargo nextest run -p switchboard-rex-delivery --test integration --run-ignored only -E 'test(live_rex::) - test(stand_in_program)'

  `REX_TEST_PROGRAM` names another Rex program than the installed one. Not covered: a Rex app that looks at the pane (the quiet window), because a server of its own has no app.
- `tests/integration/open_programs.rs`: the product against real programs that somebody opened in a private Rex server; writes the screen before and after with the outcome. Its comment names the variables.
- The live test also renames and deletes the running program, as Antigravity and Cursor do when they update themselves.
- `tests/screens`: what `format` answered for the real input lines of Claude Code 2.1.358, Codex 0.179.0, Antigravity CLI 1.6.4 and Cursor Agent 2026.12.15, signed out or with a made-up key, against a stand-in model. `src/composer_probe_test.rs` says what each must mean, and fails for a file it does not name. A new version of a program that looks different is refused until its screens are recorded.
- `tests/replies`: what Rex 1.0.2-preview.3 answered to each call of the adapter. Names, numbers, times and folders are made up, also in `tests/screens`; `api` in `block_inspect.json` is left out.
