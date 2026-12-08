# DEL-13 part A: the enrollment client

Written 22 November 2026 by the Mac Lead. It carries out the enrollment half of
`../del-13-mac-connection.html` (sections "Enrolling a Mac", "Keeping the credential good", "What the
Mac never does with a credential", the first three seam rows) under rule R45, and is checked by the first
two rows of V13's table on that page. The design decides; where this plan and the page disagree, stop and
tell the Mac Lead.

The server it talks to is sign-in's device login. Its contract, read from sign-in's code with file and
line, and the Sign-in Lead's review of this design, are kept in the Mac Lead worktree:
`tmp/2026-11-22-mac-link-driver-input/machine-device-login-server-contract.md` and
`review-mac-del13-enrollment.md`. Sign-in's code is not in this repository and is not merged; this part
is built and proven against a scripted server that plays that contract.

## Not in this part

The link to central (dial, welcome, typed calls, run registration): part B, after central's machine-login
and typed-call branches are on main. Where the machine id is kept: the owner decided D38 on 22 November: one row in the Mac's core
database (`load_or_create_machine_id` in `switchboard-machine-core-store`, the port of pull request 307's
store). Here the machine id is an INPUT handed to the client, and nothing in this part reads or writes its home. The
`codex-router` command that a person runs: last slice here, thin. No Host wiring.

## Structure and its invariants

One new crate, `switchboard-machine-enrollment`. It may depend on `workspace-ids`, `router-clock`, and the
HTTP client the repository already uses (reqwest), and external crates the workspace already has. It must
not depend on the Host, a harness, the session controller, the link crates or the existing secret store;
the store reaches it through an interface this crate declares.

| Piece | What it is |
| --- | --- |
| Answer types | One closed type per call. The poll's answer: `Pending`, `SlowDown`, `Denied`, `Expired`, `Invalid { reason }`, `Unavailable { retry_after }`, `Enrolled { .. }`. Decoded from sign-in's `{error, reason?}`; an unrecognised `error` is `Invalid`, never `Pending` |
| The credential | What is kept: the refresh token (secret), the enrollment id, central's addresses. What is never kept: the access token. Secret values are a type that cannot be printed, logged or serialized by accident (no `Debug` that shows it, no `Display`) |
| The store interface | `read`, `replace`, `remove`, declared here, implemented elsewhere. `replace` returns only after the write has landed |
| The enrollment state machine | Explicit, over `state-machine-core` if this crate may take that edge (say so in the hand-back) or a plain closed enum with a pure step function: `NotEnrolled`, `Asking { code, interval, deadline }`, `Enrolled`, `Ended { why }`. Time arrives as an input |
| The refresh owner | The only place a refresh is made. At most one in flight; other callers wait for its result |
| The sign-in client | The four HTTP calls: discovery, start, poll, refresh. Form-encoded, no authorization header on the token call, no field beyond the contract's |

Invariants, each with a named test that fails on its wrong build at an assertion:

1. **Final is final.** `Denied`, `Expired`, `Invalid` and a refresh refused for good are never retried
   automatically.
2. **Polling obeys sign-in.** No poll before the first interval has passed; `SlowDown` adds five seconds
   for the rest of the attempt; the attempt ends by the Mac's own clock at the code's expiry; `Unavailable`
   and a rate limit wait `retry_after` when given, otherwise the current interval. Injected clock only.
3. **One refresh at a time.** Two callers at once cause exactly one refresh call.
4. **New before old.** After a successful refresh the store holds the new refresh token before the new
   access token is returned to any caller; a store write that fails leaves the old token in the store
   and returns an error, and the new access token is not used.
5. **A lost answer ends the enrollment, visibly.** A refresh whose answer is lost, followed by a refresh
   refused for good, ends in `Ended` with the reason a person can act on, and the refresh token is
   removed from the store.
6. **No secret leaves.** Everything the client logs, prints, puts in an error or passes as a URL or
   argument during a full enrollment and a refresh contains no token and no device code. The test
   captures all of it and searches for the exact secret values the scripted server issued.
7. **Trust comes from the answer.** The enrollment id and central's addresses are taken from sign-in's
   response body; nothing decodes the access token.

## Slices

One commit per slice; each builds and passes alone.

1. **Types.** Answer types, the credential and secret type, the store interface, the state machine's
   states and inputs. Reading tests from hand-written literal bodies taken from the contract file (each
   answer, each error, an unknown error, a body with an extra field). No HTTP.
2. **The state machine and the refresh owner**, pure, with generated orders (Hegel) against an
   independent model for invariants 1 to 5, and a fake store.
3. **The sign-in client** against a scripted local server (in the test, on a loopback port) that plays:
   pending then approved; slow down; denied; expired; unavailable then approved; a rate limit with a wait;
   a refresh that rotates; a refresh refused for good; a body with an unknown error. Invariants 2 and 6
   here on the real HTTP path.
4. **The command.** `codex-router` gains one command that enrolls this Mac: it takes the organization id
   as an argument, shows the link and the person's code, and reports each ending in words a person can
   act on. It does not start or restart the Router. Follow the existing command structure in
   `crates/codex-router-cli`; name the command after reading how the existing commands are grouped, and
   say what you chose and why. The machine id and the store are passed in from the command's composition;
   D38 is decided (the core database), so the command's composition reads the machine id from the core
   store once that crate is on main; until then that is the one unfinished line, marked in the hand-back, and the command is not registered in the shipped command list.
5. **The build rule.** The crate's allowed edges in the architecture check, declared and resolved, by
   kind, from Cargo metadata, with a negative case per guard.

## Rules for the builder

All Rust through the signing runner; narrowest scope; check free disk first. Closed tagged unions; errors
as Rust enums; no panics outside tests; files under 1,000 lines; names say what the thing is; a doc
comment on every public type saying what it is and who makes its values, and none on a type that has a
published schema. No wall-clock waits; no source-scan tests; every new test shown failing on its wrong
build. Nothing from before the change-over is read: the existing `FleetSecretKind` and
`CentralCredential` types are not used and not extended. Commit `--no-gpg-sign`, never `--no-verify`, no
amend, no stash, no force. No push, no pull request until the Mac Lead has read the branch. No version
bump until the command is registered.

## Hand-back

`tmp/2026-11-22-del-13a-build/handback.md` in the build worktree: head; per slice the commands, counts and
exit codes; each invariant with its test and its wrong-build output; the dependency list by kind; what
could not be done as written; what was not run.

## Amendments after the independent design review of 22 November

Review: `tmp/2026-11-22-del-13-design-review/review.md` in the Mac Lead worktree (fail, 8; all taken).
These change this part; where they differ from the text above, they win.

1. **What is kept is one enrollment binding, with a generation.** The binding is: the organization the
   person enrolled into (from the command's input), the sign-in deployment it came from, the enrollment
   id (`machine_client_id`), the two ids sign-in returns under `fleet_central` kept as ids (they are not
   addresses), the machine id it was made for, and the refresh credential. Every successful rotation or
   re-enrollment makes a higher generation. The secret and the non-secret part are stored so that a
   reader never sees one generation's secret with another's metadata.
2. **One durable owner, across processes.** The enroll command and the Host are different processes. A
   lock inside one process is not enough. The store interface therefore has a conditional replace:
   "replace generation N with N+1" succeeds only if N is still what is stored. The refresh owner uses
   it; the command uses it to install a new binding; a loser re-reads and uses what won. The command
   never refreshes.
3. **What callers get is a lease.** `AccessLease { token, usable_until, binding_generation }`, and a
   request "a lease newer than generation N" for a caller whose token was just refused. Results are
   typed: a lease; not enrolled; enrollment ended (with why); sign-in unreachable (transient); store or
   configuration fault (not transient, not an ending).
4. **Sign-in rotated but the local write failed.** The old stored token is already spent. Hold the
   returned pair in memory and retry only the local write, bounded on the injected clock; do not return
   the new access token before the write lands and do not refresh again with the spent token. If the
   bound passes, the result is an explicit local credential loss: the binding is marked unusable (or, if
   even that cannot be written, the owner fails closed for the life of the process) and a person must
   enroll again. Invariant 4's "old token stays in the store" is an observation of the store, not a
   promise that the old token still works.
5. **A late completion cannot undo an ending or a replacement.** A refresh that completes after its
   binding was ended or replaced is dropped: it restores nothing and removes nothing of its successor.
   Ending removes the secret; if removal fails, an "unusable" marker is written instead, and readers
   treat either as ended.
6. **The poll is bound to the code's deadline in elapsed time.** No poll starts at or after the deadline;
   a wait asked for by sign-in is clamped to it; a success still in flight at the deadline is accepted
   only if it arrives for the attempt that is still current, and never overwrites a newer binding. All
   timing uses the injected clock's elapsed time, not its wall time.
7. **Where the refresh credential really lives is not this crate's business.** Corrected after the
   Sign-in Lead quoted the owner's record: the approved home is an encrypted envelope whose key comes from
   the Keychain, reached through an injected interface (owner, 7 November: "only macos with di"; the
   approved design: "No plaintext credential is ever written"; with no Keychain the credential stays in
   memory only; a Keychain that is present but locked, denied or damaged is an error with no fallback).
   What is forbidden for this credential is any plain-file store, in a debug build too. This crate
   declares the interface and is tested with a fake. The real adapter over the Router's encrypted store,
   with the plain-file option refused, is a separate small slice after this part, proven on a real Mac.

New invariants, each with a named test and wrong build: 8, two processes' worth of owners (two owner
instances over one fake store) never both rotate from the same generation; 9, a completion for an ended
or replaced binding changes nothing; 10, a failed local write after a successful rotation never releases
the new access token and never re-sends the spent refresh token.

## Amendments after the design's confirmation (22 November)

Confirmation: `tmp/2026-11-22-del-13-design-review/confirmation.md` in the Mac Lead worktree (three
closed, five narrowed; applied by the Mac Lead). These change this part; they win over anything above.

11. **One refresher, and it is not the command.** A conditional replace orders local writes; it cannot
    stop two HTTP rotations. The refresh owner is one object that every caller joins. Amendment 2's
    "the refresh owner and the command both use it" means the conditional replace, not refreshing.
    Invariant 8 is restated: two owners over one store is a test of the STORE contract (only one of two
    conditional replaces from the same version lands), not a claim that two owners may refresh.
12. **Installing a new enrollment against a store that moved.** If the command's conditional install
    loses to a refresh of the old enrollment, it re-reads and installs against the new version of that
    same old enrollment; if what is stored is a different enrollment, it reports a replacement conflict
    as its own typed result. It never reports success with the old binding.
13. **Endings are keyed by enrollment, results by version.** "Mark ended" takes the organization, machine
    and enrollment id and marks the latest stored version of that enrollment, whatever its version; it
    never touches a different enrollment. A refresh result is applied only to the exact version it
    started from. A binding marked unusable is re-checked after a restart before use.
14. **Enrolling again, memory-only, and the last poll.** A new device login is allowed after an ending and
    after a local credential loss. When the store reports that it has no durable home (no Keychain), the
    command says so and does not report a stored enrollment. The response to the last poll in flight at
    the deadline has its own short bound, so an attempt cannot hang past the code's life. The discovery
    answer must contain the dial address once sign-in ships it; until that head arrives the type has the
    field and the scripted server supplies it.
