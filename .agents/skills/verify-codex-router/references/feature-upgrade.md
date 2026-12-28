# Upgrade

**What a person can expect:** after a new version, everything that was there is still there.

Before the upgrade, on each Mac:

```sh
node verification/observations/features/run.ts --save-inventory "$EVIDENCE/before.json" --target "$TARGET"
```

After the upgrade, with the new version running:

```sh
node verification/observations/features/run.ts upgrade --before "$EVIDENCE/before.json" --target "$TARGET" --evidence "$EVIDENCE"
```

The inventory holds ids of sessions, messages, wakes, schedules, workspaces and threads. It holds no text, title or folder. Each kind passes when every saved id is still listed.

**It does not show:** the oldest entries, only the newest page of each kind; or that the content of an entry can still be opened. For a migration, the test on a filled store in [AGENTS.md](../../../../AGENTS.md#upgrades-and-existing-data) comes first. Open one old session and one old thread by hand as well.
