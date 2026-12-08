# R1 engine admin relay removal

Parked on 2026-11-23 at the Central Lead’s stand-down while the owner revisits the specification.

- Branch `chore/remove-engine-admin-relay`
- HEAD `cb82bc6543ece324fe12de32308fb9606473e1ce`
- Base from `origin/main` `cb82bc6543ece324fe12de32308fb9606473e1ce`

## Done and proven

The worktree was created at the commissioned base. At stand-down, `git status --short --branch` showed only the branch header and `git diff --quiet cb82bc654` exited 0. There was no tracked change to commit.

The caller check found existing engine behavior tests using the private relay. The [pre-deletion handback](2026-11-23-remove-engine-admin-relay-handback.md) records the call sites and the TypeScript search results. This is source evidence. No engine or host test result was produced.

The self-wake cancellation returned `cancelled` for wake `01a20b83-f46a-70b2-a87f-ef757c11d77d` with no next due time or dispatched delivery.

## Half done

The pre-deletion search stopped at the brief’s caller stop condition. The native Hegel test exercises retry and discard through the relay. Tokio and Worker revival tests exercise all four routes. The handback records which existing engine assertions depend on these calls.

## Not started

Product deletion, fixture changes, contract regeneration and hashing, tests, build gates, and PR drafts. No long test run was in flight at stand-down.

## Known issue

Deleting the relay while keeping the current engine tests unchanged would remove the entry point those tests invoke. The new specification needs to establish which entry point should provide that coverage.

## Resume

After the Lead supplies the revised specification and authorizes resumption, enter and verify the parked checkout with:

```sh
cd /Users/shravansunder/code/projects/codex-router.chore-remove-engine-admin-relay &&
  git status --short --branch &&
  git rev-parse --verify HEAD
```

Read the pre-deletion handback and apply the revised assignment from that checkpoint.
