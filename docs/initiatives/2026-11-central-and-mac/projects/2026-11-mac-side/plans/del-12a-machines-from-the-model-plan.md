# DEL-12 part A: the Mac's approval machines, taken from the one model

Written 22 November 2026 by the Mac Lead. It replaces the tables in `del-12a-wait-machines-plan.md`,
which were my own drawing of one end of a two-ended protocol and are no longer used.

## Scope: the core first (owner, 22 November, afternoon)

The owner cut approvals to its core: "ok lets regroup and not waste time then. focus on what we need to
have a central based approval system" and "two routers racing on enrollment sounds really off the field".
The governing scope is `approvals-core-first.md` beside the frozen tables (copy in the Mac Lead worktree,
`tmp/2026-11-22-approvals-core-first/`). It overrides everything below that it does not list.

**Built now on the Mac, as the real thing:** the run gate (Welcome, RegisterRun, Registered,
RunNotRegistered, RunRetired, EnrollmentEnded, terminal authority; one Mac runs one Router, a restart is
the only case) and one waiting request per provider approval or question (Raise, idempotent by request
id and contents digest; TooManyOutstanding answered by refusing the provider through the ordinary
one-time reply, with no deferral; Stop with request id and contents digest, owed across a reconnect;
DeliverEnding answered Received, StopOwed, NotHeld, HolderNotReady or EndingDiffers; the one provider
capability used at most once across central's ending and a local negative, with claim, final permit,
start and outcome; an ask before its session is bound refused locally; the wait continues while central
is unreachable). The model's smaller configuration.

**Later, not started, typed or stubbed until its turn:** the parked call; the delivery report and all
evidence types; the outage epoch, status events and AuthorityProbe; the first-Raise dispatcher, its
clocks and the replay cursor; the finished-receipt store. **Dropped:** every rule about two Router
processes on one enrollment.

In the tables and sections below, read only the rows the core names. Invariants in force: 1, 2, 4
(reduced to: only a Registered for the current connection's pending registration opens the gate) and 7.

## The one source

The protocol between central and a Mac was modelled once, by the Central Lead, reviewed twice, and
declared final on 22 November 2026 at 14:31 EST:

- Frozen tables: `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-19-unravel/approvals-protocol-tables-final.md`
  (copy with the same content in the Mac Lead worktree, `tmp/2026-11-22-approvals-tables-final/`).
  The Mac's half is the section **Mac transitions**; the messages are **Typed calls**.
- The executable model the tables describe: `/Users/shravansunder/code/projects/codex-router.collab-improvements/tmp/2026-11-22-approvals-model/`
  (`src/mac_machine.rs`, `src/link_steps.rs`, `RESULTS.md`, `cases.txt`).
- The wire types: crate `approval-request-protocol`, being re-derived from **Typed calls** by the Central
  Lead. The Mac uses those types and declares no second vocabulary for a call or a reply.

**A row is never patched here.** If the code cannot be written as a row says, or a row is silent on a
case the code must handle, stop and tell the Mac Lead with the row and the case; the change goes through
the model first.

## Structure

Crate `switchboard-approval-holder` (exists on `feat/approval-holder-machines`). Pure machines over
`state-machine-core`, no I/O, no clock read: time arrives as an input from the injected scheduling clock.
Each of these is an explicit machine with its own file, its own declared states and inputs, and its own
generated-order test; the layer around a machine is a machine too.

| Machine | Rows of **Mac transitions** it carries |
| --- | --- |
| The carrier and run gate | Dial start or Welcome · RegisterRun attempt · Terminal authority · First local failure or disconnect (the outage epoch, ended only by a matched success or AuthorityProbe) |
| One waiting request | Provider ask before its session is bound · Stop or terminal Raise refusal · Exact DeliverEnding · Claim, final permit, start, transport outcome · Parked call |
| The first-Raise dispatcher of a run | First Raise or deferred Raise (strictly oldest first once one is deferred; one active deferred call; a local Stop releases it) |
| The finished-receipt store of a run | Finished receipt replay (256 most recent; eviction never restores a binding) |
| Evidence, as closed types per transport | ACP evidence · Native evidence and shared binding retirement |

Invariants the tests must be able to break:

1. One provider capability is used at most once across central's ending, a local negative and an ACP
   drop error.
2. Nothing is submitted after a withdrawal or a terminal close that came before start; nothing new is
   submitted under ended authority; an operation already started may settle or stay uncertain.
3. An abandoned native possible write retires the shared socket incarnation for every writer not yet
   started on it.
4. Only a still-pending call id on the current carrier can open the gate; a result for an ended attempt
   changes nothing.
5. One status event per wait per outage epoch; an epoch does not end on a timeout, an open socket or a
   Welcome alone.
6. Once a Raise is deferred, no newer first Raise of that run is published before it.
7. No state or report says "applied" for a provider's ask. Only a parked call can say "ran with a result".

## Steps

1. **Gap list, no code.** Row by row against the crate at `423c3363b`: holds as built (file and line),
   differs (what the code does, what the row says), or missing. Include every state or input in the crate
   that no row has. Written to `tmp/2026-11-22-del-12a-rederive/gaps.md` in the build worktree.
2. **Types.** When the Central Lead sends the head of `approval-request-protocol`: the machines take its
   call and reply types as inputs and outputs. Evidence types per transport as closed enums.
3. **The machines**, one commit each, in the order of the table, each with generated orders (Hegel) for
   its invariants, shown failing on a wrong build.
4. **The model's traces as tests.** Each trace in `cases.txt` that passes through the Mac becomes a fixed
   test over the composed machines; each of the reviews' counterexamples is one of them.
5. **Order, delay and loss on the link** (Turmoil) for the carrier gate and the dispatcher: a duplicated
   wire copy, a lost reply, a displaced carrier, a late result for an ended attempt.
6. One full review, then a pull request. Nothing here is wired to a harness or to the link; that is
   DEL-12's later parts and its design page.

Rules: all Rust through the signing runner; no wall-clock waits; no source-scan tests; files under 1,000
lines; closed tagged unions; errors as Rust enums; no panics outside tests; commit per step, no push.
