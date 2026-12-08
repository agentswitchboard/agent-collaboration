## WHAT I WAS BUILDING

C8 step A lets an authenticated person list their organization’s workspaces over the same Central WebSocket endpoint that Macs use.

## STATE

`feat/central-link-admits-a-person` at `26b618b1508559037d69e98f39e57882aea3e5eb`, based on main `cb82bc654`. Dirty tree, with 33 modified files and nine untracked files. No C8 PR, push, or merge. The committed slice is the token verifier. PR 399 is a separate handback at `17906271b`, with the merge in the Lead’s hands.

## WHAT WORKS, AND HOW I KNOW

- The C8 `fleet-signin` verifier typechecked as a dependency in both `cargo check --offline -p collaboration-central-tokio -p collaboration-central-cloudflare` runs. The full commands failed on downstream compilation. Tests run for C8 were zero.
- PR 399 separately passed 16 pinned gates, including 682/682 native and 668/668 Workerd tests, with three Workerd profile skips. Its receipts are linked below.

## WHAT IS NOT BUILT OR NOT VERIFIED

The Rust call, shared policy crate, and host wiring are drafts. The base lacks the frame-limit constant the adapters import. The Workerd attachment lacks a compiled codec for person authority. The shared fixture uses `FromStr` for `OrganizationId`, which does not implement it. Socket admission, caller separation, listing, expiry, and revision closes are unproven. C8 socket tests, whole host suites, final checks, and Sign-in forwarding were not run or built as applicable. Wait for the new specification before resuming.

## WHAT I WOULD RIP OUT OR SIMPLIFY

- `crates/collaboration-central-cloudflare/src/workspace_person_socket.rs` and `crates/collaboration-central-tokio/src/workspace_person_socket.rs` duplicate framing, byte checks, and close plumbing. Use the shared checked writer and keep only physical socket work in each host.
- `crates/collaboration-central-core/src/person_link_admission.rs` lets the host pass a public `PersonLinkFacts` record back as authority. Make restored authority opaque and accept it only from the private physical attachment. `PersonLinkFacts` currently hides whether the data is merely claims or authority to act.
- The two `workspace_person_socket.rs` adapters and native `workspace_host.rs` split lifetime among a tag, a receive loop, and revision broadcast. Neither is an explicit `state-machine-core` machine. Put admission, expiry, revision, and close in one shared transition table. Keep expiry lazy and omit timers.
- PR 399’s `crates/central-link-protocol/src/socket_direct_mail.rs` and `crates/collaboration-central-core/src/mail_delivery_authority.rs` split deferred-offer state among a flag, a retirement hint, and a rescan. Use explicit claim states and carry the retired message ID through the existing commit notice. The removed 128-store-read timeout was review-driven complexity with no causal link to delivery. I found no C8 code added solely for an impossible review case.

## WHERE THINGS ARE

- Brief and governing contract are `brief-link-admits-a-person.md` and `contract-c8-one-way-in-for-people.md` in `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/`. The later no-timer ruling is Router push `01a20b81-539a-7df0-b73e-ee5e007939b1`.
- Resume command and build gaps are in `/Users/shravansunder/code/projects/codex-router.feat-central-link-admits-a-person/tmp/PARKED.md`. Its sibling directory `2026-11-23-person-on-link/` has `work-log.md`, `env.sh`, `check-development.log`, `check-tests.log`, `parked-tracked.patch`, and `parked-untracked.tar`.
- PR 399’s evidence is at `/Users/shravansunder/code/projects/codex-router.fix-central-link-offer-claim-and-limits/tmp/2026-11-23-central-link-rules/correction-2-handback.md`.

## RESIDUE

Both named worktrees remain. The C8 task directory retains its build target and draft backups. PR 399’s task directory retains its build target and receipts. No C8 build is running. The C8 self-wake was cancelled.
