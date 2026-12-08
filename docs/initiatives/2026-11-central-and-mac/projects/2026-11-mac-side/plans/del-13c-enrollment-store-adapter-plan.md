# DEL-13 part C: the adapter that stores a Mac's enrollment

Second revision, written 01:18 EST, 23 November 2026, by the Mac Lead, after one independent review found eleven
things to fix in the first (Mac Lead worktree `tmp/2026-11-22-del-13c-design-review/review.md`). Design and plan in
one file, for one builder. It closes the task "the Mac holds its enrollment credential" of DEL-13 (the owner's K4).

> **NOT READY TO BUILD, AND SUPERSEDED IN APPROACH (01:26 EST, 23 November).** The one confirmation of this second revision found eight of the eleven findings still open (Mac Lead worktree `tmp/2026-11-22-del-13c-design-review/confirmation.md`). The cause is the approach, not the wording: this file rebuilds a database transaction by hand around an encrypted file. The home of the enrollment's state is now an owner decision, D42 (`decision-enrollment-record-home.html`); I recommend a row in the core database. This file is kept as the record of option B and is not to be built from.

**Evidence used throughout:** Mac Lead worktree `tmp/2026-11-22-enrollment-store-evidence/evidence.md` (an independent
read of the client's store contract and of the encrypted secret store), and the review above. I read the trait, the
client's install, refresh and ending paths, and the secret store's key rules myself.

## What the owner decided, and what is my reading

- **His words, 22 November:** "its database is what i prefer. and the token agent receives should be keyed for that
  id not replicated everywhere for authority with device login right?" The machine id is one row in the Mac's core
  database; the credential from device login is keyed for that machine id.
- **His decision, 7 November:** only macOS, with the data key in the Keychain; no plaintext credential is ever
  written; credentials are encrypted files whose key is in the Keychain.
- **His rule, 22 November:** clean cut-over; nothing old is read or migrated. No new table or column without him.
- **My reading:** the record is addressed by the machine id and the enrollment id is inside it. One record per
  Router install. No new table, no second key. "Under that id and its enrollment" was a Lead's paraphrase.

## The record

One typed, versioned, closed union at one address, `machine_enrollment.<machine id>`:

| Case | Fields | Never in it |
| --- | --- | --- |
| no record | means `Empty`, generation 0 | |
| `Active` | generation (1 or more), organization id, the validated sign-in deployment origin, enrollment id (which is also the client id sign-in uses on refresh), the refresh credential | an access token, a lease, a raw response, a discovered link address, a second copy of the client id |
| `Ended` | generation (1 or more), typed reason, organization id, enrollment id | any credential, any address |

The machine id is the address and is not repeated in the value; the address is bound into the encryption, so a file
moved to another machine id's name does not authenticate. The whole value is decoded and checked or refused: an
`Active` or `Ended` with generation 0, an unknown version, an unknown case or a missing field is a closed
`malformed record` error, never `Empty`. No diagnostic renders the value or a key reference.

## What each operation returns

One locked, fully decoded snapshot decides every call. "Current" is that snapshot.

| Call | Current state | Result | Stored after |
| --- | --- | --- | --- |
| `read` | no record, store ready | `Empty` (generation 0) | unchanged |
| `read` | `Active(n)` / `Ended(n)` | that value, with the machine id from the address | unchanged |
| `read` | key not ready; file does not authenticate; malformed; another machine id's record present; a publication of this process still unresolved | store error (read) | unchanged |
| `replace(expected, binding)` | current generation is `expected`; `binding` is for this machine id and carries generation `expected + 1` | `Applied` | `Active(expected + 1)` |
| `replace` | current generation is not `expected` | `Superseded`, nothing written, checked before anything else about the input | unchanged |
| `replace` | generation matches but `binding` names another machine, a generation other than `expected + 1`, or `expected + 1` overflows | store error (replace), nothing written | unchanged |
| `replace` | generation matches and the current record already IS exactly the binding's successor | cannot happen: the generation would differ. A retry after a lost acknowledgement sees `expected + 1` and gets `Superseded`; the client then re-reads, as it does today | unchanged |
| `remove(expected, why)` and `mark_unusable(expected, why)` | `Active(expected)` | `Applied` | `Ended(expected + 1, why, identity of the active record)` |
| the same | current generation is not `expected` (including already `Ended` at `expected + 1`) | `Superseded` | unchanged. The client's own re-read then accepts an ending with the same identity and reason, as it does today |
| the same | `Empty` with `expected` 0, or `Ended(expected)` | store error (remove): there is no active enrollment to end | unchanged |
| any write | the store cannot write (key not ready, lock not obtained before the caller gave up, I/O failure before publication) | store error, nothing published | unchanged |
| any write | published, and the directory sync then fails | see "Publication and durability" | the new value is visible |

`remove` and `mark_unusable` are the same transition here. They share every failure mode (a missing key or a held
lock stops both), so the fallback rescues only a transient failure of the first attempt. That is weaker than a store
with an independent marker and I do not add a plaintext marker to hide it: if neither commits, the record stays
`Active` on disk, the running client keeps its in-memory fence, and after a restart the Host reads `Active` with a
credential sign-in has already refused or spent; its first refresh is answered 400 and ends the enrollment then. The
ending is late, never lost, and nothing can be issued on that credential in between.

The client's last probe after a timed-out marker expects a read that is ready at once. The adapter keeps, per
process, the last value it itself committed or read under the lock; a read that cannot take the lock immediately
returns a store error rather than waiting, so the probe either sees the committed ending or reports the timeout as
it does today. That cache is never the source for another process and is dropped on any error.

## Publication and durability

The secret store's shared write helper is not changed; account credentials and their temp-file recovery keep their
behaviour. The secret store gains one new write for this key kind only, with explicit outcomes:

1. Create a uniquely named temp file in the same directory with final permissions set before any byte is written;
   write the encrypted value; sync the file.
2. **Publication point:** rename the temp over the record.
3. Sync the directory.

| Outcome | Meaning | The adapter then |
| --- | --- | --- |
| not published | failed at or before step 2; the temp is removed (or left: see below) | returns a store error; the record is the old one |
| published and durable | step 3 succeeded | returns `Applied` |
| published, durability unresolved | step 3 failed | retries the directory sync while it still holds the lock, within the caller's wait. If it succeeds: `Applied`. If not: returns a store error AND marks this process's handle unresolved, so its reads return a store error until a later directory sync under the lock succeeds |

A re-read never upgrades an unresolved publication to a success; only a successful directory sync does. What a
crash or power loss can leave: before step 2, the old record and possibly an orphan temp; after step 2 and before
step 3 is durable, either the old record or the new one, whole, never a mix. If power loss reverts a rotation to the
old `Active` record, that record holds a refresh credential sign-in has already rotated away; the next refresh is
answered 400 `invalid_grant` and the enrollment ends, and the owner enrolls again. That is the accepted cost of not
having a transaction with sign-in; it loses an enrollment, never leaks or reuses one.

An orphan temp is never adopted, whatever it contains. Temps for this key kind are named so that the namespace
listing can tell them from a record, and are removed by the next successful write under the lock, never by a reader.

## Cancellation

A mutation runs on the blocking pool. It shares one atomic state with the future that awaits it:
`waiting -> committing` is taken by the worker immediately before step 2; `waiting -> abandoned` is taken by the
future when it is dropped. Exactly one of the two wins.

- The future is dropped first: the worker, when it reaches step 2 (or when it obtains the lock, whichever is
  first), finds `abandoned`, publishes nothing, removes its temp and releases the lock. A cancelled call can never
  publish later.
- The worker wins: the write is committed even though nobody is waiting. That is a lost acknowledgement, which the
  contract allows: the next read, in any process, shows it.

The caller's deadline is therefore always honoured (it stops waiting when it chooses), and a blocked system call can
delay only the worker, not the caller. Lock waits follow the same rule: a worker that obtains the lock after its
future was dropped does nothing.

## The lock

- One OS file lock per Router install, in the secret root, named for the enrollment. The root is taken as its
  canonical path; a root reached through a symlink resolves to the same lock file. The lock belongs to the open
  handle: it is released when the process exits, and a leftover file means nothing.
- Writes take it exclusively; reads take it shared and without waiting (a read that cannot take it at once returns
  a store error, see above).
- **Order, fixed:** the secret backend is opened (which may take the secret store's own exclusive lock for key
  set-up or migration) BEFORE the adapter exists; the adapter never opens or re-opens the backend. Inside an
  operation: enrollment lock, then the secret store's shared lock inside its own read or write. Nothing in the
  secret store ever takes the enrollment lock. The secret store's exclusive lock is never taken while the
  enrollment lock is held.

## The key kind

`machine_enrollment.` followed by exactly one canonical lower-case UUIDv7 machine id; anything else in that
namespace fails classification. It is classified encrypted in the one shared classifier, and every plaintext or
debug path of the secret store refuses both well-formed and malformed keys of the family. The reserved `fleet_` and
`central_` namespaces are untouched and are not read, written or migrated. It is not an account bundle: account
pruning, account removal and account temp recovery do not match it.

## Unavailable, another machine's record, and a reset are three different things

A read-only preflight needs no key: it lists the enrollment namespace by file name only.

| Preflight finds | Meaning | What follows |
| --- | --- | --- |
| nothing | no enrollment was ever stored here | a machine id may be created if the core database has none |
| one record, for the machine id the core database has | the normal case | the adapter is built for that id |
| a record for an id the core database does not have, or more than one record | this root holds an enrollment for another identity | NO machine id is created and no adapter is built; every command reports the fault. Nothing is deleted |
| a malformed name, a symlink | damaged | the same: a fault, nothing created |

The rule for composition (the CLI and the Host both use it, in part D): the namespace preflight runs BEFORE the
machine id is loaded or created, and the id is created only when both the core row and the namespace are empty.
That closes the hole where a lost identity row would mint a new id beside an old enrollment.

Separately, when the preflight is clean but the key is not ready (Keychain locked) or the record does not
authenticate: operations return a store error; `durability` still says `Durable`, because that describes the
backend, and the deliberate in-memory backend is the only `MemoryOnly`. The CLI reports "the enrollment cannot be
read now" and changes nothing. A legitimate reset is an explicit operator command that removes the core identity row
and the enrollment record together under the lock; it is designed with the Host's reset path and is not in this
part.

## Only the Host refreshes, by construction

A storage lock cannot stop two processes each spending the one rotating refresh credential at sign-in. The client's
refresh owner is therefore built only from a `refresh authority` value, which has no public constructor: it is
obtained by taking a second OS lock in the secret root, exclusively, for the life of the process. The Host takes it
at start; a second Host, or a CLI that tried, fails to obtain it and cannot build a refresh owner at all. The CLI's
enroll and status commands use a port that has install and read and no way to reach the refresh owner. This guards
against accident and wrong wiring, not against arbitrary code running as the user. A running Host learns of a
binding the CLI installed, or of an ending, when it next re-reads before serving or publishing a lease, which the
client already does; that latency is the chosen one for this part.

## Structure

- `codex-router-secret-store`: the key kind and its classifier entry; the one new durable write with its three
  outcomes; a namespace listing that needs no key. Existing callers and helpers unchanged.
- New crate `switchboard-enrollment-store`: the record's codec, the adapter, the enrollment lock, the preflight.
  Depends on `switchboard-machine-enrollment`, `codex-router-secret-store`, `workspace-ids`. Not on the core store
  (the machine id is passed in), the Host, the link or a harness. Its dependency rule goes in the architecture
  check with a failing example per guard.
- `switchboard-machine-enrollment`: the refresh authority type and the narrower CLI port. This changes the client's
  public surface and is part of this work.
- Registering the enroll command and composing the preflight with the core store's identity is part D and waits
  for it; the command stays unregistered here.

## Proof

Each test fails on the wrong build named; the injected clock only; no wall-clock waits.

| Check | Done and seen | The wrong build it catches |
| --- | --- | --- |
| The result table | Every row of "What each operation returns", driven on the real adapter over a temporary secret root with the deterministic test Keychain | Any row answered differently; `Superseded` after input validation instead of before; an ending that reads as `Empty` |
| The client's own contract | The client's existing install-race, refresh and ending tests run against the real adapter through a test seam that can hold a write at "before publication", "published", and "acknowledged" | An adapter that passes its own tests and breaks the client's |
| Two processes | Two OS processes on one root both replace at generation N | Two `Applied`; a lock per process |
| Publication | A fault injected before the rename, at the rename, and at the directory sync, each followed by a fresh process's read | A success reported for an unsynced rename; an error for a durable one; a mix of old and new |
| Cancellation | The future dropped before the lock, while waiting for it, at staging, and after `committing`; the worker then released | A cancelled call that publishes later; a committed one that is rolled back |
| Lock order | The Host opening the backend while a CLI holds the enrollment lock; a held lock and a non-waiting read; a killed holder | A deadlock; a read that waits; a stale file treated as held |
| The key kind | Well-formed and malformed keys on every plaintext path; a record file renamed to another machine id | A plaintext write; a transplanted record that reads |
| Preflight | Empty, exact, foreign-only, mixed, malformed, symlink; with and without a core identity | An id minted beside an old enrollment; a reader that deletes |
| Unavailable | Key not ready, record not authenticating, record malformed | `Empty`; `MemoryOnly` for a durable backend |
| Refresh authority | A CLI-shaped composition cannot name the refresh owner (a compile-fail example); a second process cannot obtain the authority | Two refreshers |
| Nothing secret leaves | Every error and log record from the adapter, captured at the most detailed level | A value or key reference in a diagnostic |

## Order

1. Secret store: key kind and classifier; the durable write and its outcomes; the keyless listing. 2. The record
codec. 3. The adapter and its lock, against the result table. 4. Cancellation and publication faults. 5. The
preflight. 6. The refresh authority and the CLI port in the client. 7. The client's contract tests on the real
adapter. 8. The dependency rule and the gate (including `cargo deny check bans` and strict Clippy on the whole
workspace).

## Calls of mine the owner can overrule

- The record is addressed by machine id, with the enrollment id inside.
- `remove` and its fallback are one transition; if neither commits, the ending happens at the next refresh after a
  restart rather than at once.
- After a power loss in the middle of a rotation the enrollment may be lost and need enrolling again.
- A root holding another identity's enrollment refuses everything until an operator clears it.
