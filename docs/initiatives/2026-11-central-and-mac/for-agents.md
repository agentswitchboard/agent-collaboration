# For agents: what each folder holds

Before editing an initiative overview, project overview or decision page, follow the [Central and Mac page convention](presentation-convention.md).

The files in this initiative that are not pages for the owner: typed records, plans, briefs, evidence and readings. Listed from what is tracked on disk on 26 November 2026, one line per file. Pages for people start at [index.html](index.html). Generated files (`*.generated.*`, `design-schema.d.ts`) are ignored by Git and not listed; run `initiative check --write` to make them.

## initiative root

### Typed files

- [agents-identity.ts](agents-identity.ts)
- [initiative-decisions.ts](initiative-decisions.ts)
- [initiative.ts](initiative.ts)

## evidence

### Evidence

- [evidence/2026-11-25-reading-and-checks/branches.md](evidence/2026-11-25-reading-and-checks/branches.md) — Branch inventory · agent-collaboration
- [evidence/2026-11-25-reading-and-checks/busy-after-turn-completes-hosted-diagnostic-line.txt](evidence/2026-11-25-reading-and-checks/busy-after-turn-completes-hosted-diagnostic-line.txt)
- [evidence/2026-11-25-reading-and-checks/busy-after-turn-completes-investigation.md](evidence/2026-11-25-reading-and-checks/busy-after-turn-completes-investigation.md)
- [evidence/2026-11-25-reading-and-checks/central-sessions-state.md](evidence/2026-11-25-reading-and-checks/central-sessions-state.md) — Central sessions at product main `ca31f9ca5`
- [evidence/2026-11-25-reading-and-checks/checks-a.md](evidence/2026-11-25-reading-and-checks/checks-a.md) — Reader A · Joined checks on main
- [evidence/2026-11-25-reading-and-checks/checks-b.md](evidence/2026-11-25-reading-and-checks/checks-b.md) — Reader B · Joined checks on main
- [evidence/2026-11-25-reading-and-checks/checks-c.md](evidence/2026-11-25-reading-and-checks/checks-c.md) — Reader C · Joined checks on current main
- [evidence/2026-11-25-reading-and-checks/compiled-cli-host-restart-investigation.md](evidence/2026-11-25-reading-and-checks/compiled-cli-host-restart-investigation.md)
- [evidence/2026-11-25-reading-and-checks/harness-common-door.md](evidence/2026-11-25-reading-and-checks/harness-common-door.md) — D51 evidence · the terminal client and Router’s harness features
- [evidence/2026-11-25-reading-and-checks/harness-evidence.md](evidence/2026-11-25-reading-and-checks/harness-evidence.md) — Harness evidence at Router `97b37e636`
- [evidence/2026-11-25-reading-and-checks/harness-lost-connection-ground-truth.md](evidence/2026-11-25-reading-and-checks/harness-lost-connection-ground-truth.md) — What a lost connection to a harness does: what I read
- [evidence/2026-11-25-reading-and-checks/harness-piece-1-type-closure.md](evidence/2026-11-25-reading-and-checks/harness-piece-1-type-closure.md) — Harness piece 1 · D33 type-closure evidence
- [evidence/2026-11-25-reading-and-checks/harness-work-seam.md](evidence/2026-11-25-reading-and-checks/harness-work-seam.md) — Host work seam and declarations-trial crosswalk
- [evidence/2026-11-25-reading-and-checks/link-piece-2-plan-review.md](evidence/2026-11-25-reading-and-checks/link-piece-2-plan-review.md)
- [evidence/2026-11-25-reading-and-checks/link-piece-2-writers.md](evidence/2026-11-25-reading-and-checks/link-piece-2-writers.md) — Link piece 2 · Mac writer and readiness evidence
- [evidence/2026-11-25-reading-and-checks/move-and-updates-inventory.md](evidence/2026-11-25-reading-and-checks/move-and-updates-inventory.md) — Controller move and Host update evidence
- [evidence/2026-11-25-reading-and-checks/part-two-ruling-45-transition-table.md](evidence/2026-11-25-reading-and-checks/part-two-ruling-45-transition-table.md)
- [evidence/2026-11-25-reading-and-checks/part-two-ruling-46-state-and-payload.md](evidence/2026-11-25-reading-and-checks/part-two-ruling-46-state-and-payload.md) — Ruling 46: the opening row and its payloads (the builder, approved by the Lead)
- [evidence/2026-11-25-reading-and-checks/people-piece-3-inventory.md](evidence/2026-11-25-reading-and-checks/people-piece-3-inventory.md) — People piece 3 source inventory
- [evidence/2026-11-25-reading-and-checks/people-without-relay-state.md](evidence/2026-11-25-reading-and-checks/people-without-relay-state.md) — People without relay · source inventory at the two main revisions
- [evidence/2026-11-25-reading-and-checks/reader-a.md](evidence/2026-11-25-reading-and-checks/reader-a.md) — Reader A · Link and messages on main
- [evidence/2026-11-25-reading-and-checks/reader-b.md](evidence/2026-11-25-reading-and-checks/reader-b.md) — Reader B · Approvals and people
- [evidence/2026-11-25-reading-and-checks/reader-c.md](evidence/2026-11-25-reading-and-checks/reader-c.md) — Reader C · Sessions and harness on main
- [evidence/2026-11-25-reading-and-checks/review-custody-waits.md](evidence/2026-11-25-reading-and-checks/review-custody-waits.md) — PR 450 · Custody waits
- [evidence/2026-11-25-reading-and-checks/review-d48-code-recheck.md](evidence/2026-11-25-reading-and-checks/review-d48-code-recheck.md) — D48 recheck · draft PR 447
- [evidence/2026-11-25-reading-and-checks/review-d48-code.md](evidence/2026-11-25-reading-and-checks/review-d48-code.md) — Independent code review · D48 · PR 447
- [evidence/2026-11-25-reading-and-checks/review-fixture-eof.md](evidence/2026-11-25-reading-and-checks/review-fixture-eof.md) — PR 449 · Optional ACP setter EOF
- [evidence/2026-11-25-reading-and-checks/review-harness-2.md](evidence/2026-11-25-reading-and-checks/review-harness-2.md) — Harness design, second review
- [evidence/2026-11-25-reading-and-checks/review-harness-3.md](evidence/2026-11-25-reading-and-checks/review-harness-3.md) — Harness design, third review · piece 1 only
- [evidence/2026-11-25-reading-and-checks/review-harness-4.md](evidence/2026-11-25-reading-and-checks/review-harness-4.md) — Harness design · piece 1 confirmation
- [evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle-107aa7d4.md](evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle-107aa7d4.md) — Lifecycle review at 107aa7d4 · 26 November 2026
- [evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle-b529da746.md](evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle-b529da746.md) — Lifecycle recheck at b529da746 · 26 November 2026
- [evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle-fa8288cc.md](evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle-fa8288cc.md) — Lifecycle recheck at fa8288cc · 26 November 2026
- [evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle.md](evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-lifecycle.md) — PR 451 · independent lifecycle review
- [evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-requests.md](evidence/2026-11-25-reading-and-checks/review-harness-part-two-code-requests.md) — PR 451 · Harness contract, requests review
- [evidence/2026-11-25-reading-and-checks/review-harness-part-two-plan.md](evidence/2026-11-25-reading-and-checks/review-harness-part-two-plan.md)
- [evidence/2026-11-25-reading-and-checks/review-harness-piece-1-code.md](evidence/2026-11-25-reading-and-checks/review-harness-piece-1-code.md) — Harness piece 1 · independent delivery review
- [evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan-2.md](evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan-2.md) — Harness piece 1 · plan confirmation
- [evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan-3.md](evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan-3.md) — Harness piece 1 · third plan review
- [evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan-4.md](evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan-4.md)
- [evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan.md](evidence/2026-11-25-reading-and-checks/review-harness-piece-1-plan.md) — Harness piece 1 · implementation plan review
- [evidence/2026-11-25-reading-and-checks/review-harness.md](evidence/2026-11-25-reading-and-checks/review-harness.md) — One contract for every harness · independent review
- [evidence/2026-11-25-reading-and-checks/review-link-2.md](evidence/2026-11-25-reading-and-checks/review-link-2.md)
- [evidence/2026-11-25-reading-and-checks/review-link-3.md](evidence/2026-11-25-reading-and-checks/review-link-3.md)
- [evidence/2026-11-25-reading-and-checks/review-link-4.md](evidence/2026-11-25-reading-and-checks/review-link-4.md)
- [evidence/2026-11-25-reading-and-checks/review-link-5.md](evidence/2026-11-25-reading-and-checks/review-link-5.md)
- [evidence/2026-11-25-reading-and-checks/review-link-6.md](evidence/2026-11-25-reading-and-checks/review-link-6.md)
- [evidence/2026-11-25-reading-and-checks/review-link-piece-1-code-2.md](evidence/2026-11-25-reading-and-checks/review-link-piece-1-code-2.md)
- [evidence/2026-11-25-reading-and-checks/review-link-piece-1-code.md](evidence/2026-11-25-reading-and-checks/review-link-piece-1-code.md)
- [evidence/2026-11-25-reading-and-checks/review-link-piece-2-code.md](evidence/2026-11-25-reading-and-checks/review-link-piece-2-code.md) — Link piece 2 · independent delivery review
- [evidence/2026-11-25-reading-and-checks/review-link-piece-3-code-recheck.md](evidence/2026-11-25-reading-and-checks/review-link-piece-3-code-recheck.md) — PR 448 · Link piece 3 correction recheck
- [evidence/2026-11-25-reading-and-checks/review-link-piece-3-code.md](evidence/2026-11-25-reading-and-checks/review-link-piece-3-code.md) — PR 448 · Link piece 3 code review
- [evidence/2026-11-25-reading-and-checks/review-link-piece-3-plan.md](evidence/2026-11-25-reading-and-checks/review-link-piece-3-plan.md)
- [evidence/2026-11-25-reading-and-checks/review-link.md](evidence/2026-11-25-reading-and-checks/review-link.md) — The Mac and Central can call each other · Independent design review
- [evidence/2026-11-25-reading-and-checks/review-move-and-updates-plans.md](evidence/2026-11-25-reading-and-checks/review-move-and-updates-plans.md)
- [evidence/2026-11-25-reading-and-checks/review-people-piece-1-code.md](evidence/2026-11-25-reading-and-checks/review-people-piece-1-code.md) — People piece 1 · independent delivery review
- [evidence/2026-11-25-reading-and-checks/review-people-piece-2-code.md](evidence/2026-11-25-reading-and-checks/review-people-piece-2-code.md)
- [evidence/2026-11-25-reading-and-checks/review-people-piece-2-plan.md](evidence/2026-11-25-reading-and-checks/review-people-piece-2-plan.md)
- [evidence/2026-11-25-reading-and-checks/review-people-piece-3-code-recheck.md](evidence/2026-11-25-reading-and-checks/review-people-piece-3-code-recheck.md) — Sign-in PR 28 · People piece 3 correction recheck
- [evidence/2026-11-25-reading-and-checks/review-people-piece-3-code.md](evidence/2026-11-25-reading-and-checks/review-people-piece-3-code.md) — Sign-in PR 28 · People piece 3 code review
- [evidence/2026-11-25-reading-and-checks/review-people-piece-3-plan.md](evidence/2026-11-25-reading-and-checks/review-people-piece-3-plan.md)
- [evidence/2026-11-25-reading-and-checks/review-pr-329-code.md](evidence/2026-11-25-reading-and-checks/review-pr-329-code.md)
- [evidence/2026-11-25-reading-and-checks/review-prompt-after-turn-completes.md](evidence/2026-11-25-reading-and-checks/review-prompt-after-turn-completes.md) — PR 453 · independent review of prompt admission after turn completion
- [evidence/2026-11-25-reading-and-checks/signed-approval-closure.md](evidence/2026-11-25-reading-and-checks/signed-approval-closure.md) — Signed person approval closure inventory
- [evidence/2026-11-25-reading-and-checks/staging-identity-inventory.md](evidence/2026-11-25-reading-and-checks/staging-identity-inventory.md) — Staging identity inventory

## projects/2026-11-approvals

### Typed files

- [projects/2026-11-approvals/deliverables/del-01-shared-request-types.ts](projects/2026-11-approvals/deliverables/del-01-shared-request-types.ts)
- [projects/2026-11-approvals/deliverables/del-02-lifecycle-machine.ts](projects/2026-11-approvals/deliverables/del-02-lifecycle-machine.ts)
- [projects/2026-11-approvals/deliverables/del-03-central-store-and-deadline.ts](projects/2026-11-approvals/deliverables/del-03-central-store-and-deadline.ts)
- [projects/2026-11-approvals/deliverables/del-04-link-family.ts](projects/2026-11-approvals/deliverables/del-04-link-family.ts)
- [projects/2026-11-approvals/deliverables/del-05-person-entry.ts](projects/2026-11-approvals/deliverables/del-05-person-entry.ts)
- [projects/2026-11-approvals/deliverables/del-06-destinations-sessions-and-notices.ts](projects/2026-11-approvals/deliverables/del-06-destinations-sessions-and-notices.ts)
- [projects/2026-11-approvals/deliverables/del-08-whole-journey.ts](projects/2026-11-approvals/deliverables/del-08-whole-journey.ts)
- [projects/2026-11-approvals/deliverables/del-12-mac-half-of-approvals.ts](projects/2026-11-approvals/deliverables/del-12-mac-half-of-approvals.ts)
- [projects/2026-11-approvals/deliverables/del-13-joined-check-one-approval-asked-and.ts](projects/2026-11-approvals/deliverables/del-13-joined-check-one-approval-asked-and.ts)
- [projects/2026-11-approvals/design-assumptions.ts](projects/2026-11-approvals/design-assumptions.ts)
- [projects/2026-11-approvals/design-decisions.ts](projects/2026-11-approvals/design-decisions.ts)
- [projects/2026-11-approvals/design-delivery.ts](projects/2026-11-approvals/design-delivery.ts)
- [projects/2026-11-approvals/design.ts](projects/2026-11-approvals/design.ts)

## projects/2026-11-central-foundation

### Typed files

- [projects/2026-11-central-foundation/deliverables/del-01-sign-in-trust-and-stamp.ts](projects/2026-11-central-foundation/deliverables/del-01-sign-in-trust-and-stamp.ts)
- [projects/2026-11-central-foundation/deliverables/del-02-transaction-and-checked-alarm.ts](projects/2026-11-central-foundation/deliverables/del-02-transaction-and-checked-alarm.ts)
- [projects/2026-11-central-foundation/deliverables/del-03-machine-login.ts](projects/2026-11-central-foundation/deliverables/del-03-machine-login.ts)
- [projects/2026-11-central-foundation/deliverables/del-06-fleet-engine-names.ts](projects/2026-11-central-foundation/deliverables/del-06-fleet-engine-names.ts)
- [projects/2026-11-central-foundation/deliverables/del-07-wire-types-for-typescript.ts](projects/2026-11-central-foundation/deliverables/del-07-wire-types-for-typescript.ts)
- [projects/2026-11-central-foundation/deliverables/del-08-workspace-list-route.ts](projects/2026-11-central-foundation/deliverables/del-08-workspace-list-route.ts)
- [projects/2026-11-central-foundation/deliverables/del-09-engine-administration-statements-checked.ts](projects/2026-11-central-foundation/deliverables/del-09-engine-administration-statements-checked.ts)
- [projects/2026-11-central-foundation/deliverables/del-10-allowance-record-kind-on-the-wire.ts](projects/2026-11-central-foundation/deliverables/del-10-allowance-record-kind-on-the-wire.ts)
- [projects/2026-11-central-foundation/deliverables/del-11-native-guard-covers-every-central-crate.ts](projects/2026-11-central-foundation/deliverables/del-11-native-guard-covers-every-central-crate.ts)
- [projects/2026-11-central-foundation/deliverables/del-12-verification-tests-no-wall-clock.ts](projects/2026-11-central-foundation/deliverables/del-12-verification-tests-no-wall-clock.ts)
- [projects/2026-11-central-foundation/deliverables/del-13-engine-owner-load-statements-checked.ts](projects/2026-11-central-foundation/deliverables/del-13-engine-owner-load-statements-checked.ts)
- [projects/2026-11-central-foundation/deliverables/del-14-direct-mark-recheck-seeks-the-message.ts](projects/2026-11-central-foundation/deliverables/del-14-direct-mark-recheck-seeks-the-message.ts)
- [projects/2026-11-central-foundation/deliverables/del-15-engine-owned-due-table.ts](projects/2026-11-central-foundation/deliverables/del-15-engine-owned-due-table.ts)
- [projects/2026-11-central-foundation/deliverables/del-16-change-record-reader.ts](projects/2026-11-central-foundation/deliverables/del-16-change-record-reader.ts)
- [projects/2026-11-central-foundation/deliverables/del-17-machine-login-on-main.ts](projects/2026-11-central-foundation/deliverables/del-17-machine-login-on-main.ts)
- [projects/2026-11-central-foundation/deliverables/del-18-central-half-of-the-contract.ts](projects/2026-11-central-foundation/deliverables/del-18-central-half-of-the-contract.ts)
- [projects/2026-11-central-foundation/design-assumptions.ts](projects/2026-11-central-foundation/design-assumptions.ts)
- [projects/2026-11-central-foundation/design-decisions.ts](projects/2026-11-central-foundation/design-decisions.ts)
- [projects/2026-11-central-foundation/design-delivery.ts](projects/2026-11-central-foundation/design-delivery.ts)
- [projects/2026-11-central-foundation/design.ts](projects/2026-11-central-foundation/design.ts)

## projects/2026-11-central-path

### Typed files

- [projects/2026-11-central-path/design-assumptions.ts](projects/2026-11-central-path/design-assumptions.ts)
- [projects/2026-11-central-path/design-decisions.ts](projects/2026-11-central-path/design-decisions.ts)
- [projects/2026-11-central-path/design-delivery.ts](projects/2026-11-central-path/design-delivery.ts)
- [projects/2026-11-central-path/design.ts](projects/2026-11-central-path/design.ts)

## projects/2026-11-first-message

### Typed files

- [projects/2026-11-first-message/design-assumptions.ts](projects/2026-11-first-message/design-assumptions.ts)
- [projects/2026-11-first-message/design-decisions.ts](projects/2026-11-first-message/design-decisions.ts)
- [projects/2026-11-first-message/design-delivery.ts](projects/2026-11-first-message/design-delivery.ts)
- [projects/2026-11-first-message/design.ts](projects/2026-11-first-message/design.ts)

### Evidence

- [projects/2026-11-first-message/evidence/2026-11-24-first-crossings-on-staging.md](projects/2026-11-first-message/evidence/2026-11-24-first-crossings-on-staging.md) — What crossed staging on 24 November 2026

## projects/2026-11-harness-contract

### Typed files

- [projects/2026-11-harness-contract/deliverables/del-02-codex-behind-the-provider-interface.ts](projects/2026-11-harness-contract/deliverables/del-02-codex-behind-the-provider-interface.ts)
- [projects/2026-11-harness-contract/deliverables/del-06-controller-out-of-the-host.ts](projects/2026-11-harness-contract/deliverables/del-06-controller-out-of-the-host.ts)
- [projects/2026-11-harness-contract/deliverables/del-07-provider-and-store-interfaces.ts](projects/2026-11-harness-contract/deliverables/del-07-provider-and-store-interfaces.ts)
- [projects/2026-11-harness-contract/deliverables/del-10-store-interface-and-hub-reads.ts](projects/2026-11-harness-contract/deliverables/del-10-store-interface-and-hub-reads.ts)
- [projects/2026-11-harness-contract/deliverables/del-11-claude-through-its-sdk.ts](projects/2026-11-harness-contract/deliverables/del-11-claude-through-its-sdk.ts)
- [projects/2026-11-harness-contract/deliverables/del-12-antigravity-through-acp.ts](projects/2026-11-harness-contract/deliverables/del-12-antigravity-through-acp.ts)
- [projects/2026-11-harness-contract/design-assumptions.ts](projects/2026-11-harness-contract/design-assumptions.ts)
- [projects/2026-11-harness-contract/design-decisions.ts](projects/2026-11-harness-contract/design-decisions.ts)
- [projects/2026-11-harness-contract/design-delivery.ts](projects/2026-11-harness-contract/design-delivery.ts)
- [projects/2026-11-harness-contract/design.ts](projects/2026-11-harness-contract/design.ts)

### Plans

- [projects/2026-11-harness-contract/plans/2026-11-25-move-and-updates-evidence-brief.md](projects/2026-11-harness-contract/plans/2026-11-25-move-and-updates-evidence-brief.md) — Evidence brief · the controller's move out of the Host, and what an update does today
- [projects/2026-11-harness-contract/plans/2026-11-25-move-and-updates-plan-review-brief.md](projects/2026-11-harness-contract/plans/2026-11-25-move-and-updates-plan-review-brief.md) — Review brief · two plans: the controller leaves the Host; updates wait for quiet and continue
- [projects/2026-11-harness-contract/plans/2026-11-25-part-two-pairs.md](projects/2026-11-harness-contract/plans/2026-11-25-part-two-pairs.md) — Harness part two · the two pairs
- [projects/2026-11-harness-contract/plans/2026-11-25-part-two-plan-review-brief.md](projects/2026-11-harness-contract/plans/2026-11-25-part-two-plan-review-brief.md) — Review brief · the plan for harness part two
- [projects/2026-11-harness-contract/plans/2026-11-25-part-two-the-rest-of-the-contract.md](projects/2026-11-harness-contract/plans/2026-11-25-part-two-the-rest-of-the-contract.md) — Harness project · part two · the rest of the contract, with ACP behind it
- [projects/2026-11-harness-contract/plans/2026-11-25-piece-0-pr-329-onto-main.md](projects/2026-11-harness-contract/plans/2026-11-25-piece-0-pr-329-onto-main.md) — Harness project · piece 0, first half · bring pull request 329 up to main
- [projects/2026-11-harness-contract/plans/2026-11-25-piece-0-pr-329-review.md](projects/2026-11-harness-contract/plans/2026-11-25-piece-0-pr-329-review.md) — Harness piece 0 · pull request 329 onto main · independent delivery review (Checker duty: review)
- [projects/2026-11-harness-contract/plans/2026-11-25-piece-1-pair.md](projects/2026-11-harness-contract/plans/2026-11-25-piece-1-pair.md) — Harness piece 1 · the pair
- [projects/2026-11-harness-contract/plans/2026-11-25-piece-1-review.md](projects/2026-11-harness-contract/plans/2026-11-25-piece-1-review.md) — Harness piece 1 · independent delivery review (Checker duty: review)
- [projects/2026-11-harness-contract/plans/2026-11-25-piece-1-work-calls-cross-the-contract.md](projects/2026-11-harness-contract/plans/2026-11-25-piece-1-work-calls-cross-the-contract.md) — Harness project · piece 1 · The work calls cross the contract, with ACP behind them
- [projects/2026-11-harness-contract/plans/2026-11-25-piece-2-evidence-brief.md](projects/2026-11-harness-contract/plans/2026-11-25-piece-2-evidence-brief.md) — Harness part two · evidence brief · where the other fourteen calls live today
- [projects/2026-11-harness-contract/plans/2026-11-25-steer-needs-a-running-turn-pair.md](projects/2026-11-harness-contract/plans/2026-11-25-steer-needs-a-running-turn-pair.md) — Harness · a steer needs a running turn · the pair
- [projects/2026-11-harness-contract/plans/2026-11-25-steer-needs-a-running-turn-review-brief.md](projects/2026-11-harness-contract/plans/2026-11-25-steer-needs-a-running-turn-review-brief.md) — Review brief · the code for "a steer needs a running turn" (D48), pull request 447
- [projects/2026-11-harness-contract/plans/2026-11-25-steer-needs-a-running-turn.md](projects/2026-11-harness-contract/plans/2026-11-25-steer-needs-a-running-turn.md) — Harness project · A steer with no running turn is refused (D48)
- [projects/2026-11-harness-contract/plans/2026-11-25-the-controller-leaves-the-host.md](projects/2026-11-harness-contract/plans/2026-11-25-the-controller-leaves-the-host.md) — Harness project · The controller leaves the Host (DEL-06, piece 5)
- [projects/2026-11-harness-contract/plans/2026-11-25-updates-wait-for-quiet-then-continue.md](projects/2026-11-harness-contract/plans/2026-11-25-updates-wait-for-quiet-then-continue.md) — Harness project · Updates wait for quiet, then the Router continues what it cut (D57, D58)
- [projects/2026-11-harness-contract/plans/2026-11-26-a-prompt-right-after-a-turn-completes.md](projects/2026-11-harness-contract/plans/2026-11-26-a-prompt-right-after-a-turn-completes.md) — Plan · a prompt sent right after a turn completes is not told "busy"
- [projects/2026-11-harness-contract/plans/2026-11-26-part-two-code-review-brief.md](projects/2026-11-harness-contract/plans/2026-11-26-part-two-code-review-brief.md) — Review brief · the code for harness contract part two

## projects/2026-11-link-and-mac-core

### Typed files

- [projects/2026-11-link-and-mac-core/design-assumptions.ts](projects/2026-11-link-and-mac-core/design-assumptions.ts)
- [projects/2026-11-link-and-mac-core/design-decisions.ts](projects/2026-11-link-and-mac-core/design-decisions.ts)
- [projects/2026-11-link-and-mac-core/design-delivery.ts](projects/2026-11-link-and-mac-core/design-delivery.ts)
- [projects/2026-11-link-and-mac-core/design.ts](projects/2026-11-link-and-mac-core/design.ts)

### Evidence

- [projects/2026-11-link-and-mac-core/evidence/2026-11-24-built-against-design.md](projects/2026-11-link-and-mac-core/evidence/2026-11-24-built-against-design.md) — Link and Mac core and the Mac half of messages
- [projects/2026-11-link-and-mac-core/evidence/2026-11-24-built-against-your-decisions.md](projects/2026-11-link-and-mac-core/evidence/2026-11-24-built-against-your-decisions.md) — Message and Mac core implementation against the owner’s decisions

## projects/2026-11-link-calls

### Typed files

- [projects/2026-11-link-calls/deliverables/del-04-the-connection.ts](projects/2026-11-link-calls/deliverables/del-04-the-connection.ts)
- [projects/2026-11-link-calls/deliverables/del-13-mac-connection-to-central.ts](projects/2026-11-link-calls/deliverables/del-13-mac-connection-to-central.ts)
- [projects/2026-11-link-calls/design-assumptions.ts](projects/2026-11-link-calls/design-assumptions.ts)
- [projects/2026-11-link-calls/design-decisions.ts](projects/2026-11-link-calls/design-decisions.ts)
- [projects/2026-11-link-calls/design-delivery.ts](projects/2026-11-link-calls/design-delivery.ts)
- [projects/2026-11-link-calls/design.ts](projects/2026-11-link-calls/design.ts)

### Plans

- [projects/2026-11-link-calls/plans/2026-11-25-piece-1-pair.md](projects/2026-11-link-calls/plans/2026-11-25-piece-1-pair.md) — Link piece 1 · the pair
- [projects/2026-11-link-calls/plans/2026-11-25-piece-1-review.md](projects/2026-11-link-calls/plans/2026-11-25-piece-1-review.md) — Link piece 1 · independent delivery review (Checker duty: review)
- [projects/2026-11-link-calls/plans/2026-11-25-piece-1-run-registers.md](projects/2026-11-link-calls/plans/2026-11-25-piece-1-run-registers.md) — Link project · piece 1 · The run registers on every connection, and status tells the truth
- [projects/2026-11-link-calls/plans/2026-11-25-piece-2-pair.md](projects/2026-11-link-calls/plans/2026-11-25-piece-2-pair.md) — Link piece 2 · the pair
- [projects/2026-11-link-calls/plans/2026-11-25-piece-2-review.md](projects/2026-11-link-calls/plans/2026-11-25-piece-2-review.md) — Link piece 2 · independent delivery review (Checker duty: review)
- [projects/2026-11-link-calls/plans/2026-11-25-piece-2-work-waits-for-registration.md](projects/2026-11-link-calls/plans/2026-11-25-piece-2-work-waits-for-registration.md) — Link project · piece 2 · Nothing but housekeeping is written before this run is registered
- [projects/2026-11-link-calls/plans/2026-11-25-piece-3-calls-reach-central.md](projects/2026-11-link-calls/plans/2026-11-25-piece-3-calls-reach-central.md) — Link project · piece 3 · A session or an approval can call central, and learns exactly how the call ended
- [projects/2026-11-link-calls/plans/2026-11-25-piece-3-code-review-brief.md](projects/2026-11-link-calls/plans/2026-11-25-piece-3-code-review-brief.md) — Review brief · the code for link piece 3, pull request 448
- [projects/2026-11-link-calls/plans/2026-11-25-piece-3-pair.md](projects/2026-11-link-calls/plans/2026-11-25-piece-3-pair.md) — Link piece 3 · the pair

## projects/2026-11-mac-cutover

### Typed files

- [projects/2026-11-mac-cutover/deliverables/del-01-machine-identity-and-addressing.ts](projects/2026-11-mac-cutover/deliverables/del-01-machine-identity-and-addressing.ts)
- [projects/2026-11-mac-cutover/deliverables/del-03-one-interface.ts](projects/2026-11-mac-cutover/deliverables/del-03-one-interface.ts)
- [projects/2026-11-mac-cutover/deliverables/del-04-old-doors-retired.ts](projects/2026-11-mac-cutover/deliverables/del-04-old-doors-retired.ts)
- [projects/2026-11-mac-cutover/deliverables/del-05-programs-started-by-the-service-manager.ts](projects/2026-11-mac-cutover/deliverables/del-05-programs-started-by-the-service-manager.ts)
- [projects/2026-11-mac-cutover/deliverables/del-09-door-types-in-types-only-crates.ts](projects/2026-11-mac-cutover/deliverables/del-09-door-types-in-types-only-crates.ts)
- [projects/2026-11-mac-cutover/deliverables/del-11-read-slice-types.ts](projects/2026-11-mac-cutover/deliverables/del-11-read-slice-types.ts)
- [projects/2026-11-mac-cutover/deliverables/del-12-what-the-mac-stores.ts](projects/2026-11-mac-cutover/deliverables/del-12-what-the-mac-stores.ts)
- [projects/2026-11-mac-cutover/deliverables/del-13-the-identifier-crate-builds-on-its.ts](projects/2026-11-mac-cutover/deliverables/del-13-the-identifier-crate-builds-on-its.ts)
- [projects/2026-11-mac-cutover/design-assumptions.ts](projects/2026-11-mac-cutover/design-assumptions.ts)
- [projects/2026-11-mac-cutover/design-decisions.ts](projects/2026-11-mac-cutover/design-decisions.ts)
- [projects/2026-11-mac-cutover/design-delivery.ts](projects/2026-11-mac-cutover/design-delivery.ts)
- [projects/2026-11-mac-cutover/design.ts](projects/2026-11-mac-cutover/design.ts)

## projects/2026-11-mac-foundation

### Typed files

- [projects/2026-11-mac-foundation/deliverables/del-01-store-and-events-crates.ts](projects/2026-11-mac-foundation/deliverables/del-01-store-and-events-crates.ts)
- [projects/2026-11-mac-foundation/deliverables/del-08-observation-cut-for-phase-2.ts](projects/2026-11-mac-foundation/deliverables/del-08-observation-cut-for-phase-2.ts)
- [projects/2026-11-mac-foundation/design-assumptions.ts](projects/2026-11-mac-foundation/design-assumptions.ts)
- [projects/2026-11-mac-foundation/design-decisions.ts](projects/2026-11-mac-foundation/design-decisions.ts)
- [projects/2026-11-mac-foundation/design-delivery.ts](projects/2026-11-mac-foundation/design-delivery.ts)
- [projects/2026-11-mac-foundation/design.ts](projects/2026-11-mac-foundation/design.ts)

## projects/2026-11-mac-side

### Typed files

- [projects/2026-11-mac-side/design-assumptions.ts](projects/2026-11-mac-side/design-assumptions.ts)
- [projects/2026-11-mac-side/design-decisions.ts](projects/2026-11-mac-side/design-decisions.ts)
- [projects/2026-11-mac-side/design-delivery.ts](projects/2026-11-mac-side/design-delivery.ts)
- [projects/2026-11-mac-side/design.ts](projects/2026-11-mac-side/design.ts)

### Plans

- [projects/2026-11-mac-side/plans/del-01-plan.md](projects/2026-11-mac-side/plans/del-01-plan.md) — DEL-01 implementation plan: the session store and the session events become crates of their own
- [projects/2026-11-mac-side/plans/del-06-plan.md](projects/2026-11-mac-side/plans/del-06-plan.md) — DEL-06 implementation plan: the controller and the request code leave the Host for a crate of their own
- [projects/2026-11-mac-side/plans/del-07-steps-1-2-plan.md](projects/2026-11-mac-side/plans/del-07-steps-1-2-plan.md) — DEL-07 implementation plan, steps 1 and 2: the contract crate, with the carrier and the send ledger
- [projects/2026-11-mac-side/plans/del-07-types-then-traits-plan.md](projects/2026-11-mac-side/plans/del-07-types-then-traits-plan.md) — DEL-07: the types the harness traits name, then the traits
- [projects/2026-11-mac-side/plans/del-08-plan.md](projects/2026-11-mac-side/plans/del-08-plan.md) — DEL-08 implementation plan: the watch tool marks where kept history ends
- [projects/2026-11-mac-side/plans/del-11-plan.md](projects/2026-11-mac-side/plans/del-11-plan.md) — DEL-11 implementation plan, part 1: the types, the schema and the build rules
- [projects/2026-11-mac-side/plans/del-11a-private-types-plan.md](projects/2026-11-mac-side/plans/del-11a-private-types-plan.md) — DEL-11 part A: the private identifier, load request and position types
- [projects/2026-11-mac-side/plans/del-12a-machines-from-the-model-plan.md](projects/2026-11-mac-side/plans/del-12a-machines-from-the-model-plan.md) — DEL-12 part A: the Mac's approval machines, taken from the one model
- [projects/2026-11-mac-side/plans/del-12a-wait-machines-plan.md](projects/2026-11-mac-side/plans/del-12a-wait-machines-plan.md) — DEL-12, first build: the Router's run id, and the two state machines of the Mac's half of approvals
- [projects/2026-11-mac-side/plans/del-12b-approval-ports-plan.md](projects/2026-11-mac-side/plans/del-12b-approval-ports-plan.md) — DEL-12 step 2: the approval ports, as compiling types
- [projects/2026-11-mac-side/plans/del-13a-enrollment-client-plan.md](projects/2026-11-mac-side/plans/del-13a-enrollment-client-plan.md) — DEL-13 part A: the enrollment client
- [projects/2026-11-mac-side/plans/del-13b-link-driver-plan.md](projects/2026-11-mac-side/plans/del-13b-link-driver-plan.md) — DEL-13 part B: the link driver, up to "welcomed"
- [projects/2026-11-mac-side/plans/del-13c-enrollment-on-the-machine-row-plan.md](projects/2026-11-mac-side/plans/del-13c-enrollment-on-the-machine-row-plan.md) — The Mac keeps its enrollment, credential included, on the Machine's own row
- [projects/2026-11-mac-side/plans/del-13c-enrollment-store-adapter-plan.md](projects/2026-11-mac-side/plans/del-13c-enrollment-store-adapter-plan.md) — DEL-13 part C: the adapter that stores a Mac's enrollment
- [projects/2026-11-mac-side/plans/del-14a-session-start-machine-plan.md](projects/2026-11-mac-side/plans/del-14a-session-start-machine-plan.md) — DEL-14 step 1: the session start's state machine, its types and its declared interfaces
- [projects/2026-11-mac-side/plans/del-15a-core-database-port-plan.md](projects/2026-11-mac-side/plans/del-15a-core-database-port-plan.md) — DEL-15 part A: the Mac's core database, ported from pull request 307
- [projects/2026-11-mac-side/plans/del-15b-message-custody-port-plan.md](projects/2026-11-mac-side/plans/del-15b-message-custody-port-plan.md) — DEL-15 part B: the Mac's message custody on the link, ported from pull request 307
- [projects/2026-11-mac-side/plans/host-wiring-for-messages-plan.md](projects/2026-11-mac-side/plans/host-wiring-for-messages-plan.md) — Connecting the message system: from tested crates to one real message between two Macs
- [projects/2026-11-mac-side/plans/proxy-quota-test-plan.md](projects/2026-11-mac-side/plans/proxy-quota-test-plan.md) — Plan: repair the proxy test that waits on real time

## projects/2026-11-messages

### Typed files

- [projects/2026-11-messages/deliverables/del-02-mac-half-of-the-contract.ts](projects/2026-11-messages/deliverables/del-02-mac-half-of-the-contract.ts)
- [projects/2026-11-messages/deliverables/del-03-the-outbox.ts](projects/2026-11-messages/deliverables/del-03-the-outbox.ts)
- [projects/2026-11-messages/deliverables/del-04-the-inbox.ts](projects/2026-11-messages/deliverables/del-04-the-inbox.ts)
- [projects/2026-11-messages/deliverables/del-05-journey-on-cloudflare-pair.ts](projects/2026-11-messages/deliverables/del-05-journey-on-cloudflare-pair.ts)
- [projects/2026-11-messages/deliverables/del-06-journey-on-second-mac-pair.ts](projects/2026-11-messages/deliverables/del-06-journey-on-second-mac-pair.ts)
- [projects/2026-11-messages/deliverables/del-07-codex-s-message-through-the-trait.ts](projects/2026-11-messages/deliverables/del-07-codex-s-message-through-the-trait.ts)
- [projects/2026-11-messages/deliverables/del-08-joined-check-a-message-reaches-a.ts](projects/2026-11-messages/deliverables/del-08-joined-check-a-message-reaches-a.ts)
- [projects/2026-11-messages/design-assumptions.ts](projects/2026-11-messages/design-assumptions.ts)
- [projects/2026-11-messages/design-decisions.ts](projects/2026-11-messages/design-decisions.ts)
- [projects/2026-11-messages/design-delivery.ts](projects/2026-11-messages/design-delivery.ts)
- [projects/2026-11-messages/design.ts](projects/2026-11-messages/design.ts)

## projects/2026-11-people-without-relay

### Typed files

- [projects/2026-11-people-without-relay/deliverables/del-06-approvals-person-entry.ts](projects/2026-11-people-without-relay/deliverables/del-06-approvals-person-entry.ts)
- [projects/2026-11-people-without-relay/deliverables/del-09-person-websocket.ts](projects/2026-11-people-without-relay/deliverables/del-09-person-websocket.ts)
- [projects/2026-11-people-without-relay/deliverables/del-16-generated-types-cut-to-internal-calls.ts](projects/2026-11-people-without-relay/deliverables/del-16-generated-types-cut-to-internal-calls.ts)
- [projects/2026-11-people-without-relay/deliverables/del-17-central-admits-a-person-and-answers.ts](projects/2026-11-people-without-relay/deliverables/del-17-central-admits-a-person-and-answers.ts)
- [projects/2026-11-people-without-relay/deliverables/del-18-a-command-line-client-for-a.ts](projects/2026-11-people-without-relay/deliverables/del-18-a-command-line-client-for-a.ts)
- [projects/2026-11-people-without-relay/deliverables/del-19-sign-in-s-pages-use-the.ts](projects/2026-11-people-without-relay/deliverables/del-19-sign-in-s-pages-use-the.ts)
- [projects/2026-11-people-without-relay/deliverables/del-20-central-tells-sign-in-when-a.ts](projects/2026-11-people-without-relay/deliverables/del-20-central-tells-sign-in-when-a.ts)
- [projects/2026-11-people-without-relay/design-assumptions.ts](projects/2026-11-people-without-relay/design-assumptions.ts)
- [projects/2026-11-people-without-relay/design-decisions.ts](projects/2026-11-people-without-relay/design-decisions.ts)
- [projects/2026-11-people-without-relay/design-delivery.ts](projects/2026-11-people-without-relay/design-delivery.ts)
- [projects/2026-11-people-without-relay/design.ts](projects/2026-11-people-without-relay/design.ts)

### Plans

- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-1-approvals-from-the-cli.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-1-approvals-from-the-cli.md) — People without relay · piece 1 · A person lists, reads and answers approvals from the command line, on their own link
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-1-pair.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-1-pair.md) — People piece 1 · the pair
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-1-review.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-1-review.md) — People piece 1 · independent delivery review (Checker duty: review)
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-closure-brief.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-closure-brief.md) — People piece 2 · evidence brief · what the signed approval routes own alone
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-pair.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-pair.md) — People piece 2 · the pair
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-review.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-review.md) — People piece 2 · independent delivery review (Checker duty: review)
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-signed-approval-routes-deleted.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-2-signed-approval-routes-deleted.md) — People without relay · piece 2 · Central stops serving a person's approvals over signed HTTP
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-code-review-brief.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-code-review-brief.md) — Review brief · the code for people piece 3, sign-in pull request 28
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-evidence-brief.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-evidence-brief.md) — Evidence brief · people piece 3 · sign-in admits the Router's command-line login and issues the approval permission
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-pair.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-pair.md) — People piece 3 · the pair
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-plan-review-brief.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-plan-review-brief.md) — Review brief · people piece 3 · sign-in admits the Router's command-line login and issues the approval permission
- [projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-sign-in-admits-the-login-and-issues-the-permission.md](projects/2026-11-people-without-relay/plans/2026-11-25-piece-3-sign-in-admits-the-login-and-issues-the-permission.md) — People project · piece 3 · Sign-in admits the Router's command-line login and issues the approval permission

## projects/2026-11-sessions

### Typed files

- [projects/2026-11-sessions/deliverables/del-01-central-half-of-sessions.ts](projects/2026-11-sessions/deliverables/del-01-central-half-of-sessions.ts)
- [projects/2026-11-sessions/deliverables/del-02-mac-half-of-sessions.ts](projects/2026-11-sessions/deliverables/del-02-mac-half-of-sessions.ts)
- [projects/2026-11-sessions/deliverables/del-03-the-switch.ts](projects/2026-11-sessions/deliverables/del-03-the-switch.ts)
- [projects/2026-11-sessions/deliverables/del-14-sessions-through-central.ts](projects/2026-11-sessions/deliverables/del-14-sessions-through-central.ts)
- [projects/2026-11-sessions/deliverables/del-16-mac-calls-central.ts](projects/2026-11-sessions/deliverables/del-16-mac-calls-central.ts)
- [projects/2026-11-sessions/deliverables/del-19-codex-session-start.ts](projects/2026-11-sessions/deliverables/del-19-codex-session-start.ts)
- [projects/2026-11-sessions/deliverables/del-20-joined-check-a-claude-session-is.ts](projects/2026-11-sessions/deliverables/del-20-joined-check-a-claude-session-is.ts)
- [projects/2026-11-sessions/design-assumptions.ts](projects/2026-11-sessions/design-assumptions.ts)
- [projects/2026-11-sessions/design-decisions.ts](projects/2026-11-sessions/design-decisions.ts)
- [projects/2026-11-sessions/design-delivery.ts](projects/2026-11-sessions/design-delivery.ts)
- [projects/2026-11-sessions/design.ts](projects/2026-11-sessions/design.ts)

### Evidence

- [projects/2026-11-sessions/evidence/2026-11-26-agent-started-sessions-t3code-orca.md](projects/2026-11-sessions/evidence/2026-11-26-agent-started-sessions-t3code-orca.md) — Agent-started sessions in T3 Code and Orca (2026-11-26)
- [projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-orca-brief.md](projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-orca-brief.md) — Evidence brief · how orca keeps a session's history
- [projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-orca.md](projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-orca.md) — Orca session history · source evidence
- [projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-t3code-brief.md](projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-t3code-brief.md) — Evidence brief · how t3code keeps a session's history
- [projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-t3code.md](projects/2026-11-sessions/evidence/2026-11-26-session-history-prior-art-t3code.md) — How T3 Code keeps session history
- [projects/2026-11-sessions/evidence/2026-11-26-session-history-router-inventory-brief.md](projects/2026-11-sessions/evidence/2026-11-26-session-history-router-inventory-brief.md) — Evidence brief · how a session's history works in the Router today, for every agent
- [projects/2026-11-sessions/evidence/2026-11-26-session-history-router-inventory.md](projects/2026-11-sessions/evidence/2026-11-26-session-history-router-inventory.md) — Session history in the Router · source inventory
- [projects/2026-11-sessions/evidence/2026-11-26-session-life-on-the-mac-brief.md](projects/2026-11-sessions/evidence/2026-11-26-session-life-on-the-mac-brief.md) — Brief · a session's whole life on the Mac, at main today
- [projects/2026-11-sessions/evidence/2026-11-26-session-life-on-the-mac.md](projects/2026-11-sessions/evidence/2026-11-26-session-life-on-the-mac.md) — 1. Create
- [projects/2026-11-sessions/evidence/2026-11-26-what-is-stored-and-how-it-is-read.md](projects/2026-11-sessions/evidence/2026-11-26-what-is-stored-and-how-it-is-read.md) — What T3 Code, Orca and the agents store, and how it is read back (2026-11-26)

## projects/2026-11-sign-in

### Typed files

- [projects/2026-11-sign-in/design-assumptions.ts](projects/2026-11-sign-in/design-assumptions.ts)
- [projects/2026-11-sign-in/design-decisions.ts](projects/2026-11-sign-in/design-decisions.ts)
- [projects/2026-11-sign-in/design-delivery.ts](projects/2026-11-sign-in/design-delivery.ts)
- [projects/2026-11-sign-in/design.ts](projects/2026-11-sign-in/design.ts)

## projects/2026-11-staging

### Typed files

- [projects/2026-11-staging/deliverables/del-01-central-on-cloudflare-staging.ts](projects/2026-11-staging/deliverables/del-01-central-on-cloudflare-staging.ts)
- [projects/2026-11-staging/deliverables/del-02-central-on-the-second-mac.ts](projects/2026-11-staging/deliverables/del-02-central-on-the-second-mac.ts)
- [projects/2026-11-staging/deliverables/del-03-both-pairs-accepted.ts](projects/2026-11-staging/deliverables/del-03-both-pairs-accepted.ts)
- [projects/2026-11-staging/deliverables/del-04-staging-tokio-pair.ts](projects/2026-11-staging/deliverables/del-04-staging-tokio-pair.ts)
- [projects/2026-11-staging/deliverables/del-05-sign-in-values-for-central.ts](projects/2026-11-staging/deliverables/del-05-sign-in-values-for-central.ts)
- [projects/2026-11-staging/deliverables/del-06-staging-cloudflare-pair.ts](projects/2026-11-staging/deliverables/del-06-staging-cloudflare-pair.ts)
- [projects/2026-11-staging/deliverables/del-07-staging-checks-that-agents-run-without.ts](projects/2026-11-staging/deliverables/del-07-staging-checks-that-agents-run-without.ts)
- [projects/2026-11-staging/design-assumptions.ts](projects/2026-11-staging/design-assumptions.ts)
- [projects/2026-11-staging/design-decisions.ts](projects/2026-11-staging/design-decisions.ts)
- [projects/2026-11-staging/design-delivery.ts](projects/2026-11-staging/design-delivery.ts)
- [projects/2026-11-staging/design.ts](projects/2026-11-staging/design.ts)

### Evidence

- [projects/2026-11-staging/evidence/2026-11-24-stood-up-against-design.md](projects/2026-11-staging/evidence/2026-11-24-stood-up-against-design.md) — Staging mapping
- [projects/2026-11-staging/evidence/2026-11-25-staging-identity-evidence-brief-2.md](projects/2026-11-staging/evidence/2026-11-25-staging-identity-evidence-brief-2.md) — Evidence brief 2 · four follow-ups on a staging person for agents
- [projects/2026-11-staging/evidence/2026-11-25-staging-identity-evidence-brief.md](projects/2026-11-staging/evidence/2026-11-25-staging-identity-evidence-brief.md) — Evidence brief · what an agent would need to act as a person on staging

## respec

### Other

- [respec/README.md](respec/README.md) — Specifying everything again: the one folder
- [respec/for-agents/checker-ledger.md](respec/for-agents/checker-ledger.md) — Checker's ledger: every check, its verdict, and what is still open
- [respec/for-agents/deliverables/01-a-mac-joins/design.md](respec/for-agents/deliverables/01-a-mac-joins/design.md) — Delivery 1 · A Mac joins: design
- [respec/for-agents/deliverables/02-an-agent-sends/design.md](respec/for-agents/deliverables/02-an-agent-sends/design.md) — Delivery 2 · An agent sends: the outbox row becomes one state machine
- [respec/for-agents/deliverables/02-an-agent-sends/outbox-row-as-it-is-and-proposed-machine.md](respec/for-agents/deliverables/02-an-agent-sends/outbox-row-as-it-is-and-proposed-machine.md) — Outbox machine step zero
- [respec/for-agents/deliverables/04-first-message/runbook.md](respec/for-agents/deliverables/04-first-message/runbook.md) — Watch the first message between two debug Routers
- [respec/for-agents/deliverables/05-a-person-connects/person-client-step-zero.md](respec/for-agents/deliverables/05-a-person-connects/person-client-step-zero.md) — Delivery 5 · Person client step zero
- [respec/for-agents/deliverables/05-a-person-connects/sign-in-route-security-review.md](respec/for-agents/deliverables/05-a-person-connects/sign-in-route-security-review.md) — Person-link security review
- [respec/for-agents/deliverables/06-the-relay-is-gone/design.md](respec/for-agents/deliverables/06-the-relay-is-gone/design.md) — Delivery 6 · The relay and its TypeScript are gone
- [respec/for-agents/deliverables/06-the-relay-is-gone/workspace-calls-step-zero.md](respec/for-agents/deliverables/06-the-relay-is-gone/workspace-calls-step-zero.md) — Workspace calls · Step zero
- [respec/for-agents/deliverables/07-one-kind-of-call/cloudflare-redeploy-fact.md](respec/for-agents/deliverables/07-one-kind-of-call/cloudflare-redeploy-fact.md)
- [respec/for-agents/deliverables/07-one-kind-of-call/the-two-families-as-they-are-and-a-proposal.md](respec/for-agents/deliverables/07-one-kind-of-call/the-two-families-as-they-are-and-a-proposal.md) — One kind of call on the link · Step zero
- [respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/design.md](respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/design.md) — Delivery 10 · Every lifecycle is a state machine: "who this Mac is"
- [respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/lifecycle-survey-2026-11-24.md](respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/lifecycle-survey-2026-11-24.md) — Workspace lifecycle survey
- [respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/message-path-lifecycles-step-zero.md](respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/message-path-lifecycles-step-zero.md) — Message-path lifecycles · Step zero
- [respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/session-turn-busy-race-investigation.md](respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/session-turn-busy-race-investigation.md) — Native skills race and design choice
- [respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/session-turn-settling-design.md](respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/session-turn-settling-design.md) — A turn is not over until it is recorded: the "provider session is busy" race
- [respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/turn-lost-with-its-owner-step-zero.md](respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/turn-lost-with-its-owner-step-zero.md) — A turn lost with its owner
- [respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/who-this-mac-is-as-it-is-and-proposed-machines.md](respec/for-agents/deliverables/10-every-lifecycle-is-a-state-machine/who-this-mac-is-as-it-is-and-proposed-machines.md) — Who this Mac is · Step Zero
- [respec/for-agents/handovers/HANDOVER-FORMAT.md](respec/for-agents/handovers/HANDOVER-FORMAT.md)
- [respec/for-agents/handovers/README.md](respec/for-agents/handovers/README.md) — Handovers, 23 November 2026
- [respec/for-agents/handovers/central/central-lead.md](respec/for-agents/handovers/central/central-lead.md) — Central Lead: handover to the Mac Lead, 23 November 2026, 22:45 EST
- [respec/for-agents/handovers/central/engine-405-HANDOVER-2026-11-23.md](respec/for-agents/handovers/central/engine-405-HANDOVER-2026-11-23.md)
- [respec/for-agents/handovers/central/engine-405-PARKED.md](respec/for-agents/handovers/central/engine-405-PARKED.md) — PR 405 parked
- [respec/for-agents/handovers/central/engine-relay-r1-PARKED.md](respec/for-agents/handovers/central/engine-relay-r1-PARKED.md) — R1 engine admin relay removal
- [respec/for-agents/handovers/central/message-proof-c7-HANDOVER-2026-11-23.md](respec/for-agents/handovers/central/message-proof-c7-HANDOVER-2026-11-23.md)
- [respec/for-agents/handovers/central/message-proof-c7-PARKED.md](respec/for-agents/handovers/central/message-proof-c7-PARKED.md) — C7 parked
- [respec/for-agents/handovers/central/person-on-link-c8-HANDOVER-2026-11-23.md](respec/for-agents/handovers/central/person-on-link-c8-HANDOVER-2026-11-23.md)
- [respec/for-agents/handovers/central/person-on-link-c8-PARKED.md](respec/for-agents/handovers/central/person-on-link-c8-PARKED.md) — C8 person link parked
- [respec/for-agents/handovers/central/session-project-404-HANDOVER-2026-11-23.md](respec/for-agents/handovers/central/session-project-404-HANDOVER-2026-11-23.md)
- [respec/for-agents/handovers/central/session-project-404-PARKED.md](respec/for-agents/handovers/central/session-project-404-PARKED.md) — Parked PR 404 · C6 session project and workspace
- [respec/for-agents/handovers/central/stored-times-HANDOVER-2026-11-23.md](respec/for-agents/handovers/central/stored-times-HANDOVER-2026-11-23.md)
- [respec/for-agents/handovers/central/stored-times-PARKED.md](respec/for-agents/handovers/central/stored-times-PARKED.md) — Central stored times parked
- [respec/for-agents/handovers/mac/enroll-command.md](respec/for-agents/handovers/mac/enroll-command.md)
- [respec/for-agents/handovers/mac/mac-calls-central-on-the-link.md](respec/for-agents/handovers/mac/mac-calls-central-on-the-link.md)
- [respec/for-agents/handovers/mac/notice-to-the-agent-and-outbox-reading.md](respec/for-agents/handovers/mac/notice-to-the-agent-and-outbox-reading.md) — WHAT I WAS BUILDING
- [respec/for-agents/handovers/mac/router-starts-the-link-once.md](respec/for-agents/handovers/mac/router-starts-the-link-once.md)
- [respec/for-agents/handovers/mac/schema-and-harness-connections-handover.md](respec/for-agents/handovers/mac/schema-and-harness-connections-handover.md) — Phase 1 Router schema and harness handoff
- [respec/for-agents/handovers/mac/send-and-status-tools.md](respec/for-agents/handovers/mac/send-and-status-tools.md)
- [respec/for-agents/handovers/mac/token-at-session-creation-and-paused-executor.md](respec/for-agents/handovers/mac/token-at-session-creation-and-paused-executor.md)
- [respec/for-agents/handovers/sign-in/sign-in-lead.md](respec/for-agents/handovers/sign-in/sign-in-lead.md) — Sign-in Lead handover to the central Lead, 23 Nov 2026
- [respec/for-agents/inventory/central-as-it-is.md](respec/for-agents/inventory/central-as-it-is.md) — Central as it is on main
- [respec/for-agents/inventory/central-open-work.md](respec/for-agents/inventory/central-open-work.md) — Central: everything open, parked on 23 November 2026 at 22:20 EST
- [respec/for-agents/inventory/mac-as-it-is.md](respec/for-agents/inventory/mac-as-it-is.md) — The Mac side as it is
- [respec/for-agents/inventory/mac-open-work.md](respec/for-agents/inventory/mac-open-work.md) — The Mac side: open work, parked
- [respec/for-agents/inventory/sign-in-handover.md](respec/for-agents/inventory/sign-in-handover.md) — Sign-in Lead handover to the central Lead, 23 Nov 2026
- [respec/for-agents/inventory/staging.md](respec/for-agents/inventory/staging.md) — Staging (Cloudflare), as deployed on 23 November 2026
- [respec/for-agents/plan.md](respec/for-agents/plan.md) — The plan
- [respec/for-agents/the-connection-to-central.md](respec/for-agents/the-connection-to-central.md) — The connection to central (the websocket): how it is, what is wrong, what is parked
- [respec/for-agents/the-path.md](respec/for-agents/the-path.md) — The path, as the central Lead mapped it for the owner on 23 November (input to the Lead's plan)
- [respec/for-agents/what-the-owner-said-2026-11-23.md](respec/for-agents/what-the-owner-said-2026-11-23.md) — What the owner said on Monday 23 November 2026, and what it means
- [respec/for-you/plan-graph.json](respec/for-you/plan-graph.json)

## tooling

### Other

- [tooling/draw-project-overview.mjs](tooling/draw-project-overview.mjs)
- [tooling/focuses.json](tooling/focuses.json)

## work-logs

### Other

- [work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/1-sign-in-builder-proof.md](work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/1-sign-in-builder-proof.md) — Sign-in private JWKS entry proof
- [work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/2-sign-in-review.md](work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/2-sign-in-review.md) — PR 27 · Sign-in private JWKS entry
- [work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/3-central-builder-hand-back.md](work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/3-central-builder-hand-back.md) — Central keys over the private Cloudflare link
- [work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/4-central-review.md](work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/4-central-review.md) — Central private keys source review
- [work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/5-central-review-fix.md](work-logs/2026-11-24/pr-27-and-431-keys-over-the-private-link/5-central-review-fix.md) — Central private keys review correction
- [work-logs/2026-11-24/pr-428-one-recipient/1-cause.md](work-logs/2026-11-24/pr-428-one-recipient/1-cause.md) — Managed Claude recipient refusal on 24 November 2026
- [work-logs/2026-11-24/pr-428-one-recipient/2-builder-hand-back.md](work-logs/2026-11-24/pr-428-one-recipient/2-builder-hand-back.md) — Managed Claude recipient and refusal text
- [work-logs/2026-11-24/pr-428-one-recipient/3-review.md](work-logs/2026-11-24/pr-428-one-recipient/3-review.md) — PR 428 · One recipient per managed Claude address
- [work-logs/2026-11-24/pr-428-one-recipient/4-staging-verification.md](work-logs/2026-11-24/pr-428-one-recipient/4-staging-verification.md) — PR 428 staging notice verification
- [work-logs/2026-11-24/pr-428-one-recipient/5-why-the-session-could-not-read.md](work-logs/2026-11-24/pr-428-one-recipient/5-why-the-session-could-not-read.md) — Why the managed Claude session could not read its inbox
- [work-logs/2026-11-24/pr-429-registry-deletion/1-step-zero.md](work-logs/2026-11-24/pr-429-registry-deletion/1-step-zero.md) — Registry deletion · step zero
- [work-logs/2026-11-24/pr-429-registry-deletion/2-builder-hand-back.md](work-logs/2026-11-24/pr-429-registry-deletion/2-builder-hand-back.md) — Deliverable 3d · Session registry deletion
- [work-logs/2026-11-24/pr-429-registry-deletion/3-review.md](work-logs/2026-11-24/pr-429-registry-deletion/3-review.md) — Registry deletion review · PR 429
- [work-logs/2026-11-24/pr-429-registry-deletion/4-verification.md](work-logs/2026-11-24/pr-429-registry-deletion/4-verification.md) — PR 429 registry-deletion verification
- [work-logs/2026-11-24/pr-430-person-door/1-builder-hand-back.md](work-logs/2026-11-24/pr-430-person-door/1-builder-hand-back.md) — Person WebSocket carrier hand-back
- [work-logs/2026-11-24/pr-430-person-door/2-review.md](work-logs/2026-11-24/pr-430-person-door/2-review.md) — Person door source review · PR #430
- [work-logs/2026-11-24/readings/codex-session-step-zero.md](work-logs/2026-11-24/readings/codex-session-step-zero.md) — Codex session start — Step Zero
- [work-logs/2026-11-24/readings/enrollment-ended-cause.md](work-logs/2026-11-24/readings/enrollment-ended-cause.md) — Sunclaw enrollment ended on 24 November 2026
- [work-logs/2026-11-24/readings/keys-over-the-private-link.md](work-logs/2026-11-24/readings/keys-over-the-private-link.md) — Central reads Sign-in keys over the private link
- [work-logs/2026-11-24/readings/mac-side-against-main.md](work-logs/2026-11-24/readings/mac-side-against-main.md) — Mac-side typed delivery against main
- [work-logs/2026-11-24/readings/old-identity-step-zero.md](work-logs/2026-11-24/readings/old-identity-step-zero.md) — Old identity · step zero
- [work-logs/2026-11-24/readings/relay-removal-map.md](work-logs/2026-11-24/readings/relay-removal-map.md) — Focus 1 · Remaining signed person relay
- [work-logs/2026-11-24/readings/session-life-central-today.md](work-logs/2026-11-24/readings/session-life-central-today.md) — Central session lifecycle at 42df58220
- [work-logs/2026-11-24/readings/session-life-mac-today.md](work-logs/2026-11-24/readings/session-life-mac-today.md) — Session life on the Mac at `42df58220`
- [work-logs/2026-11-24/readings/session-life-your-decisions.md](work-logs/2026-11-24/readings/session-life-your-decisions.md) — Session life · the owner's decisions and the existing designs
- [work-logs/2026-11-24/readings/session-start-step-zero.md](work-logs/2026-11-24/readings/session-start-step-zero.md) — Session start Step Zero
- [evidence/2026-11-26-demistify-and-central-workspace-model-notes.md](evidence/2026-11-26-demistify-and-central-workspace-model-notes.md) — Demistify and Central's workspace model: the owner's 26 November decisions as relayed by the Demistify Lead, and notes for later review (not typed as rulings yet)
