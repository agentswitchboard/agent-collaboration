# Named Antigravity CLI profiles

Run these commands from the repository root with Node.js 26 on macOS or Linux. The launcher targets stock Antigravity CLI (`agy`) 1.5.27 and uses `agy` on `PATH` by default.

```sh
node scripts/agy-profiles.ts login work
node scripts/agy-profiles.ts list
node scripts/agy-profiles.ts acp work
node scripts/agy-profiles.ts usage work
```

Choose a different name, such as `personal`, to sign in to a second profile. A name starts with a lowercase ASCII letter or digit and can contain up to 48 lowercase ASCII letters, digits, hyphens or underscores. `login` opens the native sign-in flow and refuses a profile with an existing credential. `acp` keeps its selected profile for the life of the process. `usage` streams the native quota JSON. `list` prints each name and whether a credential is present.

The default root is `$HOME/.codex-router/agy-profiles`. Use `--root PATH` after the command and the name, where applicable, to select another root beneath your home directory. Add `--agy PATH` to `login`, `acp` or `usage` to select an executable. The launcher creates new directories with mode `0700` and expects agy's saved credential to have mode `0600`. If a profile path or its metadata is unsafe, the command stops before starting agy.

This launcher selects profiles explicitly. Automatic quota routing and multi-endpoint Router integration are follow-up work.
