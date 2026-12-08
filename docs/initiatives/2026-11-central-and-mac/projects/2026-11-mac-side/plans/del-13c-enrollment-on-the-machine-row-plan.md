# The Mac keeps its enrollment, credential included, on the Machine's own row

Written by the Mac Lead, Monday 23 November 2026. **Revision 2.** Revision 1 kept the credential in a separate encrypted file and failed its review with eleven faults (`tmp/2026-11-23-del-13c-machine-row-plan-review/review.md` in the Mac Lead's worktree), as two earlier plans had. The owner then decided where the credential lives, and eight of those faults cannot occur any more. This revision answers the three that remain (cancellation, an unknown commit, the completeness of the table) and the two about the store's boundary.

## What the owner decided, newest first

- **23 November (project page D12, typed D45):** the enrollment's credential is kept **encrypted in the Machine's own row**. He asked how the Mac decrypts it and whether it is envelope encryption, and answered "sure".
- **23 November (D5, typed D42):** the Mac keeps whether it is enrolled on the Machine's own row.
- **22 November:** "Its database is what I prefer. And the token agent receives should be keyed for that id, not replicated everywhere for authority with device login, right?"
- **19 November:** a Machine is "enrolled at central or not".
- **7 November:** no credential is ever written in plain form.

## What is built

1. **One migration** in `switchboard-machine-core-store` adding three columns to `machine_identity`. No new table. No CHECK.
2. **Typed operations on that row inside the core store** (it owns its connection, its migrations and its corruption rules; no other crate runs SQL against it).
3. **A small sealing function in `codex-router-secret-store`**: encrypt and decrypt bytes with the Router's existing Keychain data key, for one named purpose. It reuses the crate's existing AES-256-GCM envelope code. No new key, no new Keychain item, no file.
4. **An adapter crate, `switchboard-machine-enrollment-store`,** implementing the enrollment crate's existing `CredentialStore` trait over 2 and 3. The trait and the enrollment client on main are not changed.

Not built here: the Host starting it, the `enroll` command using it, renewal on the link.

## The row

| Column | Meaning |
| --- | --- |
| `machine_id`, `created_at`, `updated_at` | as today |
| `enrollment_generation` INTEGER NOT NULL DEFAULT 0 | 0 means never enrolled. Valid range 0 to `i64::MAX`; a successor beyond it is refused as exhausted, never wrapped |
| `enrollment_json` TEXT, nullable | NULL exactly when the generation is 0. Otherwise one of `active { organization_id, deployment, enrollment_id }` or `ended { organization_id, enrollment_id, why }`. No secret |
| `enrollment_sealed` BLOB, nullable | Present exactly when the state is `active`: the credential, encrypted. NULL otherwise |

**The sealing binds the bytes to their row.** The associated data of the encryption is the machine id, organization id, enrollment id and generation. A sealed value moved to another row, enrollment or generation does not decrypt.

**A row is valid only as one of three shapes:** generation 0 with both other columns NULL; generation above 0 with `active` and sealed bytes present; generation above 0 with `ended` and no sealed bytes. Anything else, or JSON that does not decode, or a machine id that is not the adapter's, is **corrupt**: refused, preserved, reported with a closed typed reason, and never read as "never enrolled".

## One rule that makes every operation simple

**Every operation, reads included, is one `BEGIN IMMEDIATE` transaction on the machine row.** SQLite then orders all of them, across processes, one after another. There is no second store to keep in step.

## Each operation, every result

`expected` is the generation the caller read. "The row" means the single machine row, which must already exist and carry the adapter's machine id.

| Operation | Inside its one transaction | Result |
| --- | --- | --- |
| any | the row is missing, or its machine id is not the adapter's, or it is corrupt | `Err` of that operation's kind. Nothing is written. The adapter never creates or repairs a machine row |
| `read` | decode the row; if `active`, decrypt the sealed bytes | generation 0 → `Empty`. `ended` → `Ended` with its key and reason, with no Keychain access. `active` and decrypts → `Active`. `active` and the Keychain key is unavailable or the bytes do not decrypt → `Err(Read)`; the row is unchanged |
| `replace(expected, binding)` | check the row's generation is `expected`; check `binding.generation` is exactly `expected + 1` and representable, and its machine id is the row's; seal the credential; write generation, `active` and the sealed bytes together | generation differs → `Superseded`, nothing written. Binding's generation wrong, successor not representable, or sealing fails (Keychain locked) → `Err(Replace)`, nothing written. Written and committed → `Applied` |
| `remove(expected, why)` | check generation is `expected` and the state is `active`; write generation `expected + 1`, `ended` with the same organization and enrollment and `why`, and NULL sealed bytes | generation differs → `Superseded`. State is not `active` (empty or already ended) at the expected generation → `Err(Remove)`, nothing written. Committed → `Applied`: the credential's bytes are gone in the same write |
| `mark_unusable(expected, why)` | exactly `remove` | the same. With one store, removing the secret and recording the ending are the same write, so the fallback cannot differ from the removal |
| `durability` | none | `Durable` for the adapter over a database file; `MemoryOnly` for the in-memory test adapter |

**When the commit's outcome is not known** (the commit call returns an error or times out after it was issued). The adapter does not return yet. It opens a new immediate transaction, which waits for any writer, and reads the row: generation `expected + 1` holding exactly the bytes this call wrote (for `replace`, the sealed bytes, whose random nonce makes them unique; for `remove`, the `ended` record with this reason and key and no bytes) → `Applied`. Generation still `expected` → the write did not happen → the operation's `Err`, and the caller may try again. Anything else → `Superseded`. If that read itself fails → the operation's `Err`; nothing this call wrote can appear later, because a commit either finished before the read's transaction began or never will.

**Cancellation.** The caller's future owns the transaction. Dropped before the commit is issued: the transaction rolls back and nothing is ever visible. Dropped after the commit is issued: SQLite finishes or fails that commit on its own; any later operation, in this or another process, is an immediate transaction that waits for it, so it sees the final outcome and never an earlier one followed by a change. No detached task carries on the work.

**Two processes.** Immediate transactions serialise them. Exactly one `replace` at a given `expected` is `Applied`; the other reads the new generation and is `Superseded`.

**Crash.** Before commit: the old row. After commit: the new row, credential included. There is no state in between and nothing left behind.

## What changes for the enrollment client on main

Nothing. The review found the client does not read again after an error; with the adapter resolving an unknown commit itself, the client never has to.

## Calls in this plan that are mine (the owner can overturn)

1. Reads take the write lock too. It costs nothing visible (enrollment is read rarely) and it is what makes "nothing appears later" true across processes.
2. The generation is stored as a signed integer and is refused at its maximum. It grows by one per enrollment or renewal.
3. `mark_unusable` is the same write as `remove`.

## Proof

In the adapter crate's tests, on a real SQLite file, with the real sealing function over a test data key (the real Keychain is not used in tests), and one test binary that runs two processes:

1. Every row of the table: each result, with the row's three columns read back afterwards.
2. Two processes racing `replace` at the same `expected`: one `Applied`, one `Superseded`; the row decrypts to the winner's credential.
3. Unknown commit, both ways: a fault injected after the commit succeeds and before its result returns → `Applied` by the adapter's own re-read; a fault injected so the commit does not happen → `Err`, and a retry at the same `expected` is `Applied`.
4. Cancellation at each point (before the lock, after the write and before commit, during commit, after commit before the result) for `replace`, `remove` and `mark_unusable`: the one allowed outcome at each, checked by a second connection before and after the blocked work is released.
5. A paused `read` across a `remove` and across a `replace`: it returns the state before or after, never a mix, and a read started after sees the new state.
6. Each corrupt shape (a state with generation 0; `active` without bytes; `ended` with bytes; undecodable JSON; another machine's id; two rows) is refused with its typed reason, preserved, and never `Empty`.
7. Sealed bytes copied to a row with another generation, enrollment or machine do not decrypt.
8. No credential bytes in the database file, its WAL, any error or any `Debug` output (searched as bytes with a known fixture value).
9. The adapter never creates a machine row: on a database with none, every operation errors and the table stays empty.
10. The existing identity create, reuse and timestamp queries still pass with the added columns.
11. The enrollment client's public install and refresh paths run over this adapter (a shared harness; the client's own fake-store tests stay as they are).
12. Each test shown failing on its wrong build: a read without the immediate lock; a write without the generation check; sealing without the row's identity as associated data; returning `Err` on an unknown commit without re-reading; a detached task that commits after cancellation; treating a corrupt row as `Empty`.

## Gates

`cargo nextest run --locked -p switchboard-machine-enrollment-store -p switchboard-machine-core-store -p switchboard-machine-enrollment -p codex-router-secret-store`; `cargo clippy --locked --workspace --all-targets -- -D warnings`; `cargo fmt --all -- --check`; `cargo deny check bans`; `CARGO_TERM_COLOR=always cargo nextest run --locked -p workspace-architecture-check --run-ignored all`; `node verification/tooling/prepare-sqlx.ts --check`. No file over 1,000 lines.

## Revision 3: decisions after the confirmation (these override the text above where they differ)

The one confirmation (`confirmation.md` beside the review) closed seven of the eleven findings, left four open and added two. All six are accepted. The cause of the open ones is the same: the plan tried to keep a promise in the existing trait ("on cancellation, no uncommitted write may become visible later") that SQLite through SQLx cannot keep, because a commit that has been handed to the driver runs even if the caller has stopped waiting. The trait and its one client are the Mac Lead's, on main, with no caller. So the promise changes, and the client with it. For the builder: anything below that is still undecided, stop and ask.

**R3-1. The store's promise, restated (edit the trait's doc comments in `credential_store.rs`).** A mutation the store has admitted runs to completion in the store's own task. Cancelling or timing out the caller stops the caller waiting; it does not stop the mutation. The results are: `Applied`, `Superseded`, an error that means **definitely not committed**, and a new error `OutcomeNotKnown` (add it to `CredentialStoreError`) for when the store could not learn its own commit's result. **After `OutcomeNotKnown`, or after the caller's own timeout, nothing is known until the next successful `read`.** The old sentence about cancellation is removed.

**R3-2. The client follows that promise (`refresh_owner.rs`, `enrollment_attempt.rs`).** On `OutcomeNotKnown` or its own timeout the client reads before it decides anything. After the read: the row is `Active` with this binding's key, generation `expected + 1` and a credential equal to the one it submitted → carry on as `Applied`. Generation still `expected` → it may submit the same replace again. Anything else → the existing recheck path. It never submits again at the same `expected` without that read. For an ending: read; a matching `Ended` is success (as today); otherwise try the marker again within the existing budget; when the budget runs out report `CleanupTimedOut` as today. The client compares credentials itself; the store does not guess whose write won.

**R3-3. One owner of the connection.** The adapter owns one dedicated SQLite connection and one task that takes operations from a queue and runs them one at a time, each as one `BEGIN IMMEDIATE` transaction. The Keychain key is obtained and the credential sealed **before** the transaction begins; nothing blocking happens while the write lock is held. If the lock cannot be acquired within the core store's busy timeout, the result is the definite-not-committed error. If the commit call itself fails or its acknowledgement is lost, the task makes one new immediate read: generation unchanged → definite-not-committed error; otherwise `OutcomeNotKnown`. The store never returns `Applied` from a re-read. The paragraph "When the commit's outcome is not known" above is replaced by this.

**R3-4. The generation's range.** `BindingGeneration` itself is narrowed in the enrollment crate to `0..=i64::MAX`: `successor()` returns `None` at the maximum, `from_persisted` refuses a larger value. So the client's existing exhaustion handling fires before any token is spent, and every valid generation can be stored. An `active` row at the maximum can still be ended: the ending's generation is not advanced past the maximum in that one case; say so in the row rules and test it.

**R3-5. Order of checks in a write, and ending without the key.** Validate the single row and its machine id; then compare the generation (`Superseded` if it differs); then check the state. A `remove` or `mark_unusable` at the expected generation on a row that is not `active` is the operation's definite error with no change. Ending never decrypts: it needs only valid metadata, so it works with the Keychain locked or the sealed bytes unreadable. `read` distinguishes three failures with typed reasons inside the adapter (all surfacing as `Err(Read)`): the row is corrupt; the row is valid and the key is unavailable; the row is valid, the key is present and the bytes do not decrypt. **Known limit, accepted for this step and recorded:** the client reads before it ends, so with an unreadable credential it may not reach the ending; the Host wiring step decides who calls `mark_unusable` then.

**R3-6. The Keychain key is never regenerated under existing sealed bytes (finding A).** The secret-store crate exposes one typed capability for this purpose, obtained with a statement from the adapter of whether the machine row currently holds sealed bytes. If the Keychain item or its identity is missing and sealed bytes exist, acquisition fails closed and creates nothing. A new key may be created only when the row holds no sealed bytes and the existing rule for encrypted files also allows it. Acquisition does not open or scan the account credential files and inherits none of their migration state. A locked Keychain is a retryable failure: the capability is acquired again on the next operation. `Empty` and `Ended` rows need no key.

**R3-7. A sealer for this purpose only (finding B).** `codex-router-secret-store` exposes `seal` and `open` for the enrollment row and nothing more general: no raw key, no caller-chosen associated data, no nonce selector. The associated data is a versioned, length-prefixed encoding of a fixed domain tag, the machine id, organization id, enrollment id, generation **and the canonical deployment origin**. The existing file envelopes keep their own associated data unchanged; a value sealed for one purpose does not open for the other. The nonce is 12 random bytes from the system generator per seal, as today. `open` returns the credential in a zeroizing, redacted type and refuses an empty one. Plaintext is never bound to SQL. Sealed-byte equality is not used as proof of who committed.

**Proof, changed.** Replace proof 3 and 4 with: a mutation whose caller is dropped before it is admitted never commits; one dropped after admission may commit, and a following `read` shows the final state (drive both through the adapter's queue, and hold the commit at the driver with a test seam if one can be had without changing product behaviour; if not, say exactly what was and was not held). `OutcomeNotKnown` is returned, never `Applied`, when the acknowledgement is lost. Add: the client paths over the real adapter (install; rotation with a lost acknowledgement, then the read and the equal-credential check; explicit ending; refresh-driven ending; the marker within its budget); the busy path; the generation at its maximum, including ending there; each associated-data field changed alone; purpose separation both ways; a missing Keychain item with sealed bytes present creating no key; a first install creating one. The wrong builds to show failing become: returning `Applied` from a re-read; the client retrying at the same `expected` without a read; sealing without the deployment origin; a new key generated while sealed bytes exist; a write holding the lock across the Keychain call; treating a corrupt row as `Empty`.

**Touches, so the builder knows the scope:** `switchboard-machine-core-store` (migration, typed row operations), `codex-router-secret-store` (the purpose-specific sealer and key capability, existing behaviour unchanged), `switchboard-machine-enrollment` (trait docs, one error variant, the generation's range, the client's read-after-unknown), the new `switchboard-machine-enrollment-store`, and `workspace-architecture-check` for the new crate's edges. No CHECK beyond booleans, no TRIGGER, uniqueness only as a separately named index.

### Revision 3, pinned further (four points the builder raised before slice 1)

**R3-4a. No special case at the maximum.** Replace the last sentence of R3-4. A binding's generation may be at most `i64::MAX - 1`: the successor used for a new binding is refused when it would reach `i64::MAX`. An ending's successor may be `i64::MAX`. So every write advances the generation by exactly one, an `active` row can always be ended, and an unchanged generation after an unclear commit always proves nothing was written. An `ended` row at `i64::MAX` cannot be replaced: the definite error, exhausted.

**R3-2a. Budgets for the read after an unknown result.** One second (the core store's busy timeout) is reserved for that read out of each existing budget: rotation gives its replace the budget less one second; an ending gives its marker the budget less one second. Install has no deadline today and simply awaits the read. If that read is busy or fails, the mutation stays unresolved: the client returns its existing transient failure for that path (rotation: the result that makes the caller check again later; ending: `CleanupTimedOut`) and **does not start an ending, another replace or any other mutation** while an earlier one is unresolved. The next attempt begins with a read, as every attempt already does.

**R3-6a. What makes "no sealed bytes" safe when a key is created.** The Keychain's own add-if-absent is the only way a key is created: if another process added one first, the add fails as a duplicate and the existing key is read. Order: read the row; if it holds sealed bytes, the key must already exist and none is created; if it holds none and the Keychain has no item, add-if-absent. Then the write transaction's generation check is the authority: a replace prepared against a stale `Empty` read is `Superseded`. If a key had been deleted and another process's `active` row exists that it sealed, that row reads as "the bytes do not decrypt" and is never silently replaced. The existing metadata-only check for encrypted files (existence, without reading, migrating or listing account credentials) may be used; opening or scanning account bundles may not.

**R3-7a. The stored bytes and the associated data, exactly.** `enrollment_sealed` is: one version byte `0x01`, then the 12-byte nonce, then the AES-256-GCM ciphertext with its 16-byte tag. Anything else, or a wrong length, is a corrupt row. The associated data is: the ASCII bytes `switchboard.enrollment-row`, one zero byte, one version byte `0x01`, then for each of machine id, organization id, enrollment id and deployment origin, in that order, a 4-byte big-endian length followed by the UTF-8 bytes (ids in their canonical lowercase hyphenated form; the origin as the validated canonical origin string), then the generation as 8 bytes big-endian. The capability's inputs are a typed `EnrollmentRowContext { machine_id, organization_id, enrollment_id, deployment, generation }`, the credential in its zeroizing type for `seal`, the stored bytes for `open`, and, at acquisition, whether sealed bytes are present.

**R3-2b. What the caller is told when the read after an unknown result also fails.** The result names what is true. Rotation: `LeaseUnavailable::Store(OutcomeNotKnown)`. Install: `EnrollmentFailure::Store(OutcomeNotKnown)`. Refresh-driven ending: today's projection is kept, `LeaseUnavailable::Ended { why }`, locally fenced: the enrollment has ended at sign-in whatever the local record says, and the next attempt, which begins with a read, retries the durable ending. Explicit ending: `CleanupTimedOut`, as today.

### Revision 3, pinned for slice 3 (sent to the builder by message on 23 November, 07:28 EST; recorded here so the plan is the one home)

**S3-1. The stored JSON of the enrollment column.** One object tagged by `"state"`, camelCase, unknown fields refused. Active: `{ state: "active", organizationId, deployment, enrollmentId }`. Ended: `{ state: "ended", organizationId, enrollmentId, why }`. `why` is an object tagged by `"kind"`: `denied`, `expired`, `refreshRefused`, `refreshClientDisabled`, `localCredentialLost`, `revoked`, `inactive`, and `invalid` with a `reason` (the existing `InvalidReason`, camelCase). A stored value that does not decode is a corrupt row, never `Empty`.

**S3-2. Timestamps.** `updated_at` is set by every enrollment write from the injected clock. `created_at` is never changed by an enrollment write.

**S3-3. No dependency from the core store to the enrollment crate.** The core store owns the stored types of its own row and offers one operation: begin immediate, decode the row, hand it to a closure that returns the new row or an abort, write it only if the generation still matches, commit. The enrollment store adapter supplies the closure and maps between its types and the stored ones.

**S3-4. Which sealed bytes are corrupt.** Only a wrong version byte or a length under 30 bytes (1 + 12 + 16 + at least one byte) is structural corruption. A failure of the AEAD itself is "the bytes do not decrypt": the row is valid and unreadable, and an ending may still erase it.

**S3-5. The enrollment key path only.** The guard of R3-6 applies to the enrollment key capability. The older secret-store opener is not changed in this step; that the Host obtains the enrollment key capability, with the row's witness, before the older opener runs is a requirement on the Host wiring step (W3).

**S3-6. Migration order after pull request 385.** Main gained `20261123000000_inbox_expiry.sql`. This step's migration is `20261123000001_machine_enrollment.sql`. Proof adds: a fresh database through all five migrations, and a database at main's four that then applies this one.

**S3-7. Two additions from the link's lease (wiring plan, W2), so the stored format changes once.** `EnrollmentEnd` and the stored `why` gain `EndedByCentral` (`endedByCentral`): central said on the connection that the enrollment ended, with no finer cause. Nothing in this step produces it. `AccessLease` gains `key: EnrollmentKey`, the enrollment the lease was issued for.

**S3-8. The witness and the read.** "One `BEGIN IMMEDIATE` per operation" means per mutation. A replace: one autocommit `SELECT` of the row (the witness: `Empty`, `Ended`, or `Active` with sealed bytes), then Keychain work with no lock held, then the one immediate transaction, which decodes the row again and applies only if the generation still matches. The witness is never trusted past that check. A read: one autocommit `SELECT` (a single statement is its own snapshot), then, with no lock held, the key is acquired and the bytes opened only if that snapshot was `Active`, with that snapshot's identity and generation as the associated data. The answer is the row as of the snapshot. Each is one operation on the queue.

**S3-9. Admission.** An operation is admitted when the worker starts it, not when it is queued. If the caller's reply channel is already closed at that moment, the operation is discarded without touching the database; once started it runs to completion. Reads go through the same first-in-first-out queue as mutations, so a read issued after a timeout is answered only after every earlier operation has run or been discarded: an unchanged generation in that read proves nothing was written and nothing is still to come.

**S3-10. R3-2b, last clause corrected.** After a refresh-driven ending whose durable marker failed, the next lease answers from the local fence, as the code does. The durable ending is completed by a later `end_enrollment` for that key. The caller of that is the link's lease adapter (wiring plan, W2).

**S3-11. Which commit failure is "not known".** Only the `COMMIT` statement itself. A failure before `COMMIT` is issued is definite: rolled back, the definite error, no probe. The core store's commit wrapper reports which stage failed as a typed two-case error; its other callers map both to the error they return today.

**S3-12. The sealer's input types (replaces the last sentence of R3-7a).** The pin made `codex-router-secret-store` depend on the enrollment crate, which put a collaboration dependency (`workspace-ids`) in the proxy's tree; the architecture check rejected it, correctly. The sealer and key capability stay in the secret-store crate and take a context type defined there (machine id, organization id, enrollment id, deployment origin, generation, as validated plain values) and `codex-router-core`'s zeroizing `SecretString`. The enrollment store adapter is the only place the two type families meet: it converts the credential and builds the context in the canonical forms of R3-7a. The stored bytes and the associated data are unchanged, pinned by a fixed-input test. The architecture policy is not changed.

**S3-12, corrected the same morning.** `codex-router-core`'s `SecretString` only redacts; it does not zeroize (the Mac Lead had not read it). The sealer therefore takes and returns a purpose-only credential type defined in the secret-store crate: zeroizing on drop, redacted, not serializable, refusing empty. The adapter converts to and from the enrollment crate's `SecretValue` without an unzeroized copy. Core's `SecretString` is unchanged; making it zeroizing is a separate follow-up.

### Pins after the one code review (23 November; review at `tmp/2026-11-23-enrollment-storage-code-review/review.md` in the Mac Lead's worktree; five findings, all accepted)

**S3-13. Which results are definite.** "Not known" is always safe, because the client reads before deciding, but it is not given where the store knows nothing was started: a request the worker never started returns the definite not-committed error, and the worker finishes a started operation before a normal shutdown. An error from the driver's `commit()` cannot be split into "never dispatched" and "acknowledgement lost", so it is treated as issued and unknown. Accepted limit.

**S3-14. One boundary for creating a key.** A replace holds one cross-process coordination boundary from its witness read, through acquiring or creating the key and sealing, to the end of its immediate transaction, and reads the witness again immediately before any key creation. Order: that boundary first, SQLite second; Keychain work never inside the SQLite transaction.

**S3-15. A replace authenticates what it replaces.** Before replacing an `Active` row, its sealed bytes are opened with their own identity and generation; if they do not open, the replace returns its definite error and the row is preserved. Ending remains the only way to clear an unreadable row.

**S3-16. The fence before the wait.** A refresh-driven ending publishes its local fence before it waits on storage and before any path can report the ending; taking the state lock for that is not charged to the clean-up budget.

**S3-17. An ending already durable is success.** After a timeout or unknown, a read showing the exact key ended for the requested reason at any generation at or after the expected one is success, with no further mutation.

### After the one confirmation (23 November; `confirmation.md` beside the review; four findings)

**S3-14 is withdrawn.** Three of the four findings were faults of the cross-process lock S3-14 introduced: it could be released before an issued commit settled, a waiting publisher could starve the holder's Keychain call, and two handles on one database could use two lock files. The lock protected only one case: the Keychain item disappearing between two processes' steps. In that case the row sealed under the lost key is already unreadable, with or without the lock; a new key created then destroys nothing. So the enrollment path takes no cross-process lock. What stays is R3-6a: a key is created only when the witness shows no sealed bytes and the Keychain has no item, by add-if-absent, with the witness read again immediately before the add; the generation check in the one immediate transaction is the only write authority. **Accepted limit, a call by the Mac Lead:** if the Keychain item is removed while another process holds an active row, a new key may be created; that row reads as not decrypting, and the remedy is the one for any unreadable row: end it, then enroll again. A test pins this by name.

**S3-18. A replace compares what it authenticated.** The authenticated snapshot is carried into the immediate transaction and the locked row is compared with it (identity, metadata, generation and sealed bytes) before the prepared replacement is accepted. Any same-generation difference fails the write and leaves the row alone.

**S3-19. The store can be closed.** The owner has an explicit close: stop admission, let the started operation finish, await the worker and close its connection. A request queued behind the started one gets the definite not-started error. The Host calls it at shutdown in the wiring step.

**S3-20. One store identity on a first install.** Two fresh processes could each mint a store id and overwrite the same marker, leaving the committed row unreadable under the loser's Keychain item name. On the enrollment path the identity is published without clobbering: a synced private temp file, then create-if-absent; on "already exists" the process discards its own and reads the winner's. No lock. The legacy opener is unchanged.

**S3-21. Two first starts of the machine database.** The WAL pragma's read-to-write upgrade skips SQLite's busy handler, so one of two simultaneous first starts could fail with "database is locked" (a test on main failed for this twice on 23 November). Journal mode is persistent, so only the first conversion needs the upgrade: opening the machine database is tried again on that one error, a bounded number of times within the existing busy-timeout budget, and the original error is returned if it is still busy. No lock.
