# Connecting the message system: from tested crates to one real message between two Macs

Written by the Mac Lead, Monday 23 November 2026. The owner, this morning: "please move project forward, by that I mean implementation and actual work." Evidence for every statement here: `tmp/2026-11-23-host-wiring-evidence/evidence.md` in the Mac Lead's worktree (main `d3bfc7c9e`).

## Where main is

The outbox, the link and the inbox are on main and nothing starts them. The old message commands and tools were already removed from main, so **main today cannot send a message between sessions at all**. You still run 0.1.125, which can.

## The gaps, one per slice

Each slice is its own branch and pull request. The Host only starts and wires; every decision lives in a crate below it.

| # | Slice | What it supplies | Waits on |
| --- | --- | --- | --- |
| W1 | **Who is on this Mac** | A production answer to "is there exactly one session with this id on this Mac?" for an arriving message | nothing: **starts now** |
| W2 | **The link's lease** | The adapter from a stored enrollment and its refresh to the driver's token and address | enrollment storage (in build) |
| W3 | **Starting it** | The Host opens the core database, builds the enrollment store, the lease, the driver and custody, and stops them on shutdown | W1, W2 |
| W4 | **Sending and asking** | The agent-facing commands and tools: send a message, ask what happened to it, see what is still in the outbox | W3; the names of the commands must be read from the owner's tool design first |
| W5 | **Handing a message to its agent** | A kept inbox row becomes one short notice in an open, idle session; the "seen" receipt; reading the inbox | W3; the exact per-program transitions the owner asked for (D4) |
| W6 | **Telling the sender** | Outcomes reach the sending session, short and batched | W5 (same notice writer) |

The first real message between two Macs needs W1 to W5. The proof that it works is on two enrolled debug Routers, not in a test process.

## W1 in full: who is on this Mac

**What the owner decided, newest first.** 23 November (D8): refusal reasons are exactly "no such session" and "two sessions match"; "session closed" is not a reason. 22 November: a terminal session outside the Router is allowed for messaging only ("yes, but they have no authority because they have no tokens"; "no approval is needed, it's just for messaging for now"). 19 November: a message for a session that exists but is not running stays with the Router until that session next runs; a message never starts a session. 19 November, rule R4: a Router that cannot find the session id, or finds it under more than one provider, refuses for good with that reason.

**What exists.** Custody already declares the question and its four answers (`switchboard-message-custody/src/recipient_sessions.rs`): `KnownOnce`, `UnknownSession`, `AmbiguousSession`, `CouldNotTell`. Nothing in production answers it. Custody refuses for good on the two middle answers and defers on `CouldNotTell`.

**What is built.**

1. In `switchboard-message-custody`: a small trait, `SessionInventory`, that one source of sessions implements, and one pure function that combines the sources' answers into the four above. No I/O in the function.
2. In the Host: one thin adapter per source implementing that trait, and nothing else. The sources are the three places a session can live on a Mac: Codex sessions, Claude and Cursor sessions the Router manages, and Claude terminal sessions.

**One source's answer** is one of: `Has(n)` sessions with this id (open or saved, whether running or not; n counts distinct sessions, not views of one); `HasNone`, stated with authority; `CannotTell` (the source is unavailable, still loading, or errored).

**The combination, every case:**

| Sources' answers | Result | Why |
| --- | --- | --- |
| any source says `CannotTell`, and the others total 0 or 1 | `CouldNotTell` | absence is not proven; a wrong refusal is for good |
| the total across sources is 2 or more, whatever else is unknown | `AmbiguousSession` | two matches cannot become one |
| every source answered, total exactly 1 | `KnownOnce` | |
| every source answered, total 0 | `UnknownSession` | a closed session that no source lists any more is this case |

A session that is saved and not open counts as present: the message waits for it. A session ended for good, which its source no longer lists, does not.

**Not in W1:** whether the session is ready for a notice now (that is W5), remembering which source held it, any change to custody's intake.

**Proof.** The pure function over every row above, generated over all combinations of three sources. Each Host adapter against its real source with a session present, absent, duplicated within the source, and the source unavailable. One custody test with the real combination: an offer for an unknown id is refused once, one for a duplicated id is refused as ambiguous, one during an unavailable source is deferred and not refused. Each shown failing on its wrong build (an unavailable source read as "none"; two matches read as one; a saved session read as absent).

### W1 as it is on main (pull request 390, 23 November). This section governs; the two sections around it are the plan as first written and are wrong where they differ

The first plan had two assumptions of the Mac Lead's that review and the Schema Lead showed to be false: that the terminal registry's lookup could be trusted as it was, and that a Codex session is found either in the holder or in the stored catalogue. What main does:

- **A source answers** a proved count and whether it saw everything: complete *n*, or at least *n*. The fold: two or more proved is "two sessions match"; otherwise any source that is not complete makes the message wait; otherwise one is accepted and zero is "no such session". The directory takes three named sources and cannot be built with one missing. Sources are asked together under one injected deadline and the answer resolves as soon as two matches are proved.
- **Codex.** A presence lease owned by each validated binding covers a session that is attached and has had no first turn. A lease hit or a row in a complete stored read answers without any call. An id that cannot parse as a Codex thread id makes no call; with no stored row it is complete zero. For any other id still unplaced: one fresh list-only read of loaded threads on the admitted generation of this Mac's managed backend, with no cursor and no cache; a continuation, a malformed reply, a timeout, an unavailable gate or a retired generation is "at least", never zero. **After a live miss the lease and the stored read are checked again**, because a thread can save itself and unload in between; only then is it complete zero. A missing state file is a completed empty stored view, not a proof of absence by itself: before Codex is ready the same empty catalogue makes the message wait; a loaded-only exact id is accepted; "no such session" needs all three sources proved empty. Scope: one managed backend; a separately run Codex process is not counted.
- **Sessions the Router manages.** As pinned below (saved records for both endpoints, a live or loading owner, the same id under both endpoints is two). One store and one connection; a live owner with the store unavailable is "at least one".
- **Terminal sessions.** A fresh census for each lookup, never shared and never cached, one at a time by a single permit, bounded by the lookup's deadline. A record counts only when its process is shown to be the record's own: the start time the record carries (`procStart`) must equal what `ps` reports now; a different start is a reused PID and the record is ignored; a record without it falls back to the registration stamp. Anything unproved makes the census incomplete. Named limit: a PID reused within the same displayed second cannot be told apart.
- **The same id in two sources is two.**

### W1, pinned after the builder read the three sources

**One source's answer changes shape.** It must be able to say "at least one, and I could not see everything". So a source answers `{ at_least: n, complete: true | false }` instead of the three values above. The combination is the same table: a total `at_least` of 2 or more is `AmbiguousSession`; otherwise any source that is not complete gives `CouldNotTell`; otherwise 1 is `KnownOnce` and 0 is `UnknownSession`.

**Codex.** The unarchived stored catalogue, read to its end for a miss and compared by exact id, plus the threads the Router holds live before they have a stored row; a live thread and its stored row are one session. An archived thread is not present. No stored-state file at all means no Codex sessions: complete, zero. A file that cannot be opened or read: not complete. The stored id is a primary key, so this source never reports two.

**Claude and Cursor sessions the Router manages.** The saved record is asked once per endpoint, for both endpoints whether or not the endpoint is enabled now: a saved session is a session, and its message waits. A live or loading owner with no saved record yet also counts as one. The same id under both endpoints is two. An endpoint whose store cannot be read makes this source not complete, while what the other endpoint found still counts.

**Claude terminal sessions.** The registry's lookup is trusted as it is: a living session counts whether or not it can be written to now; several live claims count as several; a stopped terminal is not listed and does not count; an unreadable live record with no known match makes this source not complete.

**The same id in a managed session and a terminal session is two claims.** The registry cannot say they are one conversation, so the answer is `AmbiguousSession`, as your rule R4 says for more than one.

**Codex, one more rule.** A session the Router holds open is present whatever its stored row says. The count is 1 when the holder has the id or the unarchived catalogue has it, never 2. With the holder: complete, 1, even with no state file, an unreadable one, or an archived row. Without the holder the catalogue alone decides.

## W2 in full: the link's lease

Read on main `24e387993`: `switchboard-central-link/src/lease_source.rs` and `link_driver.rs`, `switchboard-machine-enrollment/src/refresh_owner.rs`, `enrollment_binding.rs`, `enrollment_outcome.rs`, `credential_store.rs`, `discovery_answer.rs`.

**What exists.** The driver asks a `LeaseSource<Binding>` for a token (`acquire`, optionally "newer than this version") and tells it when the link has learned the enrollment ended (`end`). The enrollment crate's `RefreshOwner` reads the stored enrollment, refreshes at sign-in and returns an `AccessLease` (token, usable until, generation); it also ends an enrollment durably (`end_enrollment`). Nothing joins the two. The driver is also given `DriverSettings { binding, address }` through a watch channel that nothing fills.

**What is built.** One small crate, `switchboard-link-lease` (it depends on both crates above; neither depends on the other, and neither gains a dependency). It holds two things and no policy of its own:

1. `EnrollmentLeaseSource`, implementing `LeaseSource<EnrollmentKey>` over a `RefreshOwner`. The binding is the `EnrollmentKey` (organization, machine, enrollment), which is what the trait's comment already says a binding is.
2. `LinkSettingsSource`, a task that fills the driver's settings channel from the stored enrollment and sign-in's discovery answer.

**`acquire`, every result.** `newer_than: Some(LeaseVersion(n))` becomes `AccessRequest::NewerThan(generation n)`; `None` becomes `Usable`. The lease version is the binding generation.

| `RefreshOwner::lease` returns | The driver is told | Why |
| --- | --- | --- |
| a lease whose enrollment is the binding asked for | `LinkLease { window { binding, version = generation, usable_until }, token }` | |
| a lease for a different enrollment than the one asked for | `Unavailable`, retry in one second | the settings are about to change; the driver must not dial with another enrollment's token |
| `NotEnrolled` | `Unavailable`, retry in one second | same: the settings source will publish "no binding" |
| `Ended { why }` | `EnrollmentEnded` | |
| `SignInUnreachable { retry_after }` | `Unavailable` with that delay, or 30 seconds when sign-in gave none | |
| `StaleAccessGrant` | `Unavailable`, retry in one second | the owner already retried once |
| `Store(_)`, any variant, including the new `OutcomeNotKnown` | `Unavailable`, retry in five seconds | the store's next read decides; a locked Keychain is this case |
| `OversizedRefreshReply`, `Configuration(_)` | `Fault` | retrying cannot help |

For the first two rows `AccessLease` gains the `EnrollmentKey` it was issued for (a field added in the enrollment crate; the owner already holds the binding when it builds the lease).

**`end`, every cause.** The trait's `end` is not async and must have submitted the retirement before it returns. The adapter owns one task and an unbounded queue of (key, cause); `end` pushes and returns. The task calls `end_enrollment` and, on `CleanupTimedOut` or `OutcomeNotKnown`, tries again after five seconds until the store shows the enrollment ended or shows a different enrollment. It never gives up silently: while a retirement is unfinished, `acquire` for that key answers `EnrollmentEnded`.

| The link's cause | Stored ending |
| --- | --- |
| `Revoked` | `revoked` |
| `Inactive` | `inactive` |
| `ConnectionEnrollmentEnded` | `endedByCentral`, a new stored kind: central said so on the connection and gave no finer reason. Not recorded as `revoked`, which would claim a cause nobody stated |
| `LeaseRefused` | this cause only arises after `acquire` answered `EnrollmentEnded`, so the owner has already fenced the ending and knows its reason. The adapter asks the owner to finish that fenced ending (a small new method on `RefreshOwner` that writes the durable marker with the fenced reason; a no-op when the store already shows it ended). Without this, an ending whose first durable write failed would stay in memory only until the next start |

This closes the limit recorded in the storage plan (R3-5: who ends an enrollment whose credential cannot be read): the ending needs no decryption, and this task is the caller.

**The settings.** The stored active enrollment holds the organization, the sign-in deployment and the enrollment id. It does not hold central's address, and nothing new is stored for it: the access token lives in memory only, so every Router start already needs sign-in before the link can open, and the same sign-in answers discovery. The settings source:

1. reads the stored enrollment at start and whenever the enrollment client reports a change (a watch the client already can give: after install, rotation and ending);
2. `Empty` or `Ended` → publishes `binding: None`; the driver shows "not enrolled" or the ending;
3. `Active` → asks the deployment's discovery document for `link_url`, fills in the organization id, validates it as a secure address and publishes `binding: Some(key)` with that address. Discovery unreachable → keeps the last published settings if the key is unchanged, otherwise publishes the binding with the address error the driver already has a status for, and asks again after 30 seconds;
4. an unreadable row (corrupt, key unavailable, does not decrypt) → publishes nothing new and asks again after five seconds; the status the owner sees for this is W3's (the Host reads the typed reason).

**Not in W2:** starting any of it (W3), the status text a person sees, enrolling (the device login command is its own slice after W3).

**Proof.** The table rows, each as a test over a real `RefreshOwner` on the real row store with a scripted sign-in: every `lease` result to its driver result; a lease for another enrollment never reaching the driver; each ending cause to its stored kind; `end` returning at once and the ending landing after a store that first times out; `acquire` answering ended while a retirement is unfinished. The settings source over the real store and a scripted discovery: each of the four cases, and an enrollment replaced while discovery is unanswered publishing only the newer one. One test with the real driver from the network-test harness: enroll, connect, central revokes, the row is ended, the driver stops. Wrong builds shown failing: `NotEnrolled` mapped to `Fault`; a store error mapped to `EnrollmentEnded`; `ConnectionEnrollmentEnded` stored as `revoked`; `end` awaiting the store; the address taken from a stale enrollment.

## W5, the part the owner asked for (D4): how the Router knows its notice is written

Evidence, read on main `24e387993` with file and line for every step: `tmp/2026-11-23-notice-written-evidence/evidence.md` in the Mac Lead's worktree. Nothing below is built; today no production code hands an inbox row to a session.

**What the owner decided, newest first.** 23 November (D4): "this cannot be a catch-all. this needs to be very specific state transition for not having proper feedback. how does the router know it's done?" Earlier (M9): the agent gets each message once, as a short notice once a minute; a message never starts a session; any session that is open and idle may begin a turn for it; for what counts as seen he chose "C. The Router's completed write is enough", adding "for now simple is better until we need otherwise. We can make this easy to change to the harness receiving the steer". Never write a notice twice (D41).

**One rule for every program: a notice is written only into a session that is open and idle.** That is his sentence, and it removes the hardest cases: no steering into a running turn, no queue inside a program. A session that is busy at the mark is tried at the next mark.

**What "the write completed" is, per program.** Each is one observation the code already has.

| Program | The Router does | "Written" is | The Router cannot tell when |
| --- | --- | --- | --- |
| Codex | reads the thread's state (must be idle), then `turn/start` with the notice and the message id as the client id | the reply to `turn/start` carrying a turn id | the request was sent and the connection closed, timed out or answered with something unreadable before that reply. Nothing on main reads history back to find the notice |
| Claude or Cursor that the Router runs | asks the session's owner for an idle prompt | the owner's writer took the prompt (the code's "prompt taken"); the program's own answer comes only when the whole turn ends, which is too late to be the signal | the Router stopped between asking and the take (a crash). After the take, a program that dies is still "written": the Router's write completed, which is what he chose |
| Claude in a terminal | checks the terminal reports idle, then writes two lines to its socket | every byte of both lines accepted by the socket | some bytes were accepted and then the write failed or timed out. The terminal never answers, so even a full write does not say the terminal read it; by his choice C the full write counts |

**The states of one kept message, the same for every program.**

```mermaid
stateDiagram-v2
  [*] --> Kept
  Kept --> Kept: mark passes, session not open or not idle
  Kept --> Writing: mark, session open and idle
  Writing --> Kept: definitely not written (refused before anything was sent)
  Writing --> Written: the program's signal in the table
  Writing --> NotKnown: a case in the last column
  Written --> SeenOwed: "seen" receipt goes to central
  NotKnown --> SeenOwed: the agent reads its inbox
  SeenOwed --> [*]
```

- `Writing` is saved **before** anything is sent. A Router that restarts and finds a row in `Writing` moves it to `NotKnown`; that is how "never twice" holds across a crash.
- `NotKnown` gets **no second notice** for that message, ever. It stays in the inbox. It is listed whenever the agent reads its inbox, and a later notice for another message says how many are waiting, so it is found then. Its "seen" receipt is sent only when the agent actually reads it, because that read is certain.
- `Written` sends "seen" at once, as he chose.
- The change he said should stay easy (the program confirming it received the notice) is one edit: what counts as the signal in the middle column. The states do not change.

**What this needs that does not exist.** The inbox row must be able to say `Writing` and `NotKnown`. Whether the states the row has today can carry these two is checked first in W5; if a new stored value is needed, that is the owner's line and is put to him before it is built.

**Lead calls here, his to overturn:** idle-only for every program (it follows his sentence, but he did not say "never steer"); for a session the Router runs, "prompt taken" rather than the end of the turn; a terminal must report idle before the write (today's code writes whatever the terminal reports).

**Correction from the Schema Lead (owner of the Router's connections to the programs), 23 November.** For Codex, "idle only" cannot be enforced: the program's `turn/start` starts a turn or steers into one that another client began after the Router's idle read, and answers the same way for both. So for Codex the turn id proves the notice was accepted, not that it began a new turn. Disposition, the Mac Lead's call: accepted as it is. The Router still reads idle first and writes only then; in that race the notice lands inside the turn that just started. It is written once either way, and "written" and "not known" keep their meanings. No Codex-side precondition is added (Remote Control stays as shipped, D35).

**Second note from the Schema Lead, 23 November: an error from Codex after the write may have happened is "not known", never "not written".** After Codex has accepted input into a turn, a later step of the same request can still fail and answer with an error; main's general mapping reads any error on such a request as "not sent". The notice writer does not use that mapping: for `turn/start`, only a failure before the request left is "not written"; an error answer, like a timeout or lost reply, is "not known". Proof adds two cases: the race, a lost reply, the next mark and a restart together, counting exactly one write; and an error answer after acceptance, which must not lead to a second notice.

## W3, requirements collected before it is planned in full

- **Reuse what the Host already starts** (the Schema Lead's source check of main `788958662`, his notes at `feat-codex-app-server-contract/tmp/2026-11-22-del-02-source-notes.md:396`): the recipient directory is given the Host's existing generation gate, unmaterialized-thread holder, terminal registry, provider store, supervisor and clock. A new empty holder or a separate generation gate would each break a different path. His proposed proof: one production-wiring test, and two wrong-wiring controls (a fresh holder; a separate gate) that must fail.
- **The enrollment key capability is obtained with the row's witness before the older secret-store opener runs** (storage plan, S3-5).
- **The enrollment store is closed at shutdown** (storage plan, S3-19), after the link driver and custody have stopped.
- **The terminal inventory is given custody's own event sink** for its one operator event.
- **Codex coverage scope** stays as named on main: this Mac's one managed backend; a separately run Codex process is not counted.

## W2, pinned after the builder read it against main `bb017ad5a` (23 November). These govern over the W2 section above where they differ

**W2-1. Exact key, one context.** `RefreshOwner` gains a key-aware entry: the stored binding's key is compared with the asked key before any sign-in call and after every reread. A different key, including an ending that belongs to a different key, is a new typed result (`DifferentEnrollment`): no refresh is spent and nothing is retired; the adapter answers "unavailable, one second". W2 serves one injected context (organization, deployment, machine); a changed organization or deployment is W3's to rebuild. A lease version too large for a generation, and an access token that cannot be a wire token, are faults.

**W2-2. The adapter finishes a started refresh.** Each acquire runs inside a task the adapter owns and tracks; the driver only waits for its result, so a dropped wait drops nothing. The adapter can be closed: it refuses new work and waits for started tasks.

**W2-3. A read of the enrollment's state that does not decrypt.** The store trait and the real store gain a metadata-only read (empty; active with key and generation; ended with key, reason and generation). Ending an enrollment uses it, so an enrollment whose credential cannot be read can still be ended. A row whose metadata does not decode is an error and is left alone. This closes the limit the storage plan recorded.

**W2-4. Retirement.** The first reason seen for a key wins. From the moment the link reports an ending, the adapter answers "ended" for that key, and checks again just before returning a lease. Finishing a fenced ending keeps the owner's generation ceiling: already ended → nothing written; no fence and the row active → nothing written, so a stale refusal spares a newer credential; fence present → written only at or below the ceiling. Any storage error is retried for that key after five seconds; one key never delays another. Closing makes one last attempt for each pending retirement and returns the list still unfinished; it does not hang.

**W2-5. The driver is not changed.** The cause "central ended this enrollment on the connection" is mapped and tested at the adapter only. The real-driver proof asserts no redial for the retired key.

**W2-6. Knowing the enrollment changed.** The store raises an in-process signal on every successful install, rotation and ending, and on an unknown outcome that may have committed. Because another process can change the row (the enroll command), the settings source also reads the metadata every 15 seconds; a constant, not a setting. After a discovery answer it reads again before publishing: a rotation of the same enrollment keeps a matching address; a newer or ended enrollment wins. If the first read fails it publishes "no binding" and tries again after five seconds.

**W2-7. Discovery.** The HTTPS template becomes a secure WebSocket address keeping host, port and path. A template with a query the dial address refuses is not stripped: the binding is published with that address error. Unreachable → the last good address for the same enrollment and deployment is kept if there is one; asked again after 30 seconds, or after the answer's own retry time. An invalid answer or an address that fails validation → the address error is published and the older address is not kept.

**W2-8. Edges and proof.** The new crate may depend directly on the link client, Tokio and the clock crate. The enrollment store gets a test-support feature for its injected Keychain, absent from default and release builds. The one real-driver test lives in the network-test crate with development-only edges.

**W2-9. What the metadata read and an ending look at.** The metadata read checks the shape and type of the generation and the enrollment record and does not look at the sealed column at all. An ending needs valid metadata and nothing else: it ends the enrollment and clears the sealed column whatever that column holds. The storage plan's S3-4 remains the rule for reads of the credential. A row whose metadata is invalid is left untouched by everything.

**W2-10. Settings never need the credential.** The active metadata carries the deployment, and the settings source uses metadata-only reads at start, on the signal, on the 15-second detector and before publishing. Keychain and decryption failures are lease results; how a person sees them is W3.

**W2-11. Closing the adapter is bounded.** It refuses new work, waits five seconds for started tasks, then aborts what is left and returns which keys had work unfinished. No new deadline inside the owner's reads.

**W2-12. A stale refusal releases its fence.** When finishing a refusal finds a newer active generation of the same enrollment, nothing is written and the adapter's pending fence for that key is dropped; a key that really ended keeps its fence. The driver's own handling of an ended key is not changed.

**W2-13. An enrollment for another context.** An active enrollment observed for a different organization or sign-in deployment than the one the owner and client were built for is published with the address error; no discovery call is made with the stale client and no previous address is kept. W3 rebuilds for it.

**W2-14. A failed read after start.** The published settings stay as they were and the read is tried again after five seconds.

**W2-15. A released fence can be set again.** After a stale refusal released a key's pending fence, a new cause may fence that key again. A terminal fence keeps its first cause and never reopens.

### W2 after its one code review (23 November; eight findings, all accepted; review at `tmp/2026-11-23-link-lease-code-review/review.md` in the Mac Lead's worktree)

Four of the eight had one cause: two authorities for "may this enrollment be refreshed" (a fence in the adapter and one in the owner), an in-flight refresh not tied to an enrollment, and an owner that could be shared. So:

**W2-16. One authority, per enrollment: the owner.** Its in-flight refresh is recorded with the enrollment it is for; a caller for another enrollment never joins it, drives it or receives its result. The retirement fence lives in the owner, is set synchronously when the link reports an ending, and is checked at the last point before every call to sign-in and again before a lease is returned. The adapter keeps no fence. The adapter takes the owner by value; after a forced close nothing can resume an unfinished refresh, and what was unfinished is in the list close returns. This replaces W2-4's "fence in the adapter" and W2-12's wording about the adapter's fence.

**W2-17. A provisional and a definitive cause are kept apart.** A refusal reported by the lease itself is provisional; revoked, inactive and "ended by central" are definitive. A definitive cause that arrives behind a provisional one is kept. If the provisional one proves stale only it is released, and the waiting definitive cause is processed at once, with no gap in which the enrollment could be leased.

**W2-18. Settings never show an enrollment that has been replaced.** The first successful observation of a different enrollment publishes it at once with the unresolved-address error while its discovery runs. A change seen on the final reread is handled directly. A discovery result is not published if the in-process change signal moved since its final read.

**W2-19. Close and timers.** The close deadline is taken at the first close call. The five-second retry of a failed metadata read never shortens a discovery retry time for the same enrollment.

**W2-20. An unreadable credential of a different enrollment** is answered as "different enrollment", from the metadata, before the credential is opened.

- **Calls from central must not drop the link** (found by the Schema Lead, confirmed in source on main `c1a92e42a`: `link_driver.rs` ends the socket on any call from central). Before the Mac's half of approvals or the parent notice is switched on, the Mac has a call path that answers every call it knows with its typed reply (the approval notice: received or not here, without waiting for an idle session) and answers a call it does not know with a typed refusal that keeps the link. Central sends no call to a Mac that has not shown it can receive one. Agreed with the Central Lead as a rollout order, not yet as types.

### W2 after its one confirmation (23 November; the eight closed, four more found; `confirmation.md` beside the review)

Three of the four had one cause again: retirement was still done by submitting work to a queue from several places, and whoever failed to submit lost it. So the submission is removed.

**W2-21. The fence is the whole truth and the supervisor reconciles it.** An entry for an enrollment is a refusal (with the generation sign-in refused, and optionally a definitive cause waiting behind it) or a definitive ending, and is either durable or not yet. Only the owner creates a refusal, always with its generation; the link's revoked, inactive and ended-by-central create a definitive one. The supervisor attempts the ending for every entry that is not yet durable, at once and then every five seconds, whoever is or is not still waiting for a lease. A refusal that proves stale becomes its waiting definitive cause in the same step, or is removed if nothing waits. Closing makes a final attempt and returns the enrollments still not durable. This replaces W2-4, W2-12, W2-15 and the queueing in W2-16 and W2-17.

**W2-22. The link's own "lease refused" does nothing in the adapter.** It arises only after the owner answered "ended", so the owner already holds the entry with its real generation. (The first plan said this; the Mac Lead let it grow into a second mechanism and that mechanism produced two rounds of findings.)

**W2-23. The credential read is told which enrollment it is for.** It compares the asked enrollment with the same row it would open, before any Keychain or decryption work, and answers "different enrollment". This replaces W2-20's two reads.

**W2-24. A generated-history test of the retirement states**, with five invariants: no lease and no sign-in call after a definitive cause; a refusal at one generation never ends a later one; with healthy storage every entry that is not stale becomes durable with no callback and no waiter; closing returns every enrollment not yet durable; an entry is removed only as a stale refusal with nothing waiting.

## W3 in full: the Host starts the message system

Written 23 November from `tmp/2026-11-23-host-start-evidence/evidence.md` in the Mac Lead's worktree (main `c1a92e42a`; the lease crate at its branch). Before it is built: one plan review, and W2 on main.

**What the owner decided.** "codex-router-host only starts and orchestrates processes and wires; no logic" (21 November). No Router session without central; an unenrolled Router starts nothing of this (21 November). One Machine, one row (23 November). So the Host constructs and connects; every rule lives in a crate below it.

**What exists.** Every piece is on main (W2's on its branch) and nothing constructs any of them. The Host has no central link, no mail owner and no enrollment or link status today, so nothing is replaced. The Host has two lifetimes: the whole process (`HostRuntime::run_owned`) and the collaboration runtime inside it, which is rebuilt when the Codex app-server comes back with a changed schema. The three inputs "who is on this Mac" must reuse (the generation gate, the unmaterialized-thread holder, the terminal registry, with the provider store, supervisor and clock) are created in the collaboration runtime's composer.

### The one design choice: where the message system lives

```mermaid
flowchart TB
  subgraph host["Host process · whole lifetime"]
    subgraph collab["Collaboration runtime · rebuilt on a changed Codex schema"]
      inputs["gate · holder · terminal registry<br/>provider store · supervisor · clock"]
      msg["Message system (new)"]
      inputs --> msg
    end
  end
  msg -- "one link" --> central["Central"]
```

**Chosen: inside the collaboration runtime, built by its composer and closed by its shutdown.** Its inputs are all in scope there and are the very objects the rest of the runtime uses, which is what the Schema Lead's source check requires (a second holder or a separate gate each break a path). Cost: when the collaboration runtime is rebuilt, the link to central closes and reopens. Nothing is lost by that: the outbox and inbox are durable, and central re-offers on reconnect. The alternative, a message system that outlives the rebuild and is handed new inputs each time, needs a swap mechanism for three live inputs and a rule for a lookup that is in flight during the swap. That is machinery for a rare event, so it is not built.

### What is built

1. **A new crate below the Host, `switchboard-message-system`**, holding the one type the Host constructs. It depends on the core store, the enrollment store and client, the lease crate, the link driver and custody. The Host depends on it; it does not depend on the Host. Its inputs are plain: the router root's directory, the secret root, the clock, the three session inventories (as custody's trait objects) and an event sink.
2. **`MessageSystem::start(inputs)`**:
   - loads or creates the machine id from the core database in the router root;
   - opens the enrollment store (which takes the key capability with the row's own witness; nothing here opens the older secret store first);
   - opens the outbox and the inbox on the same database file;
   - builds the recipient directory from the three inventories it was given;
   - builds custody and starts its task;
   - starts the **link supervisor** (below);
   - returns a handle holding custody's command handle (for the tools of W4), the link status, and what `close` needs.
3. **The link supervisor**, a small explicit state machine in that crate, because the sign-in client and the refresh owner are built for one organization and one sign-in deployment and those come from the stored enrollment:

   | State | Event | Next |
   | --- | --- | --- |
   | No link | metadata shows an active enrollment for (organization, deployment) | build the sign-in client, the refresh owner, the lease adapter, the settings source and the driver for that pair → Linked |
   | No link | metadata shows empty or ended | stay; the status says not enrolled or ended |
   | Linked(pair) | the settings source reports an enrollment for a different pair (W2-13) | close the lease adapter (bounded), stop the driver and settings source → No link, then re-evaluate |
   | Linked(pair) | the enrollment ends | stay Linked; the driver shows the ending (it does not redial that enrollment) |
   | any | close | close in the order below |

   It reads metadata only, on the store's change signal and the 15-second detector the settings source already uses. Custody is not rebuilt across these transitions: it keeps its lane handle, and a lane with no driver is simply not ready.
4. **In the Host**: three thin adapters already exist (the inventories). Added: the composer constructs them from its existing gate, holder, registry, provider store, supervisor and clock, constructs `MessageSystem`, and keeps the handle on the collaboration runtime; the runtime's shutdown closes it first, before the provider supervisor and stores it borrows from. The holder and the terminal registry become fields the composer can pass (they are local variables today). A production event sink that writes each custody event to the Host's log.
5. **Calls from central.** The driver answers a call it does not handle with the typed unknown-call reply and keeps the link (contract C5, item 4), and the Mac sends its capabilities frame with an empty list after the welcome. This is the smallest part of C5 and belongs here, because this is the step that first opens a real link.

### Closing, in order, each bounded

1. custody's task (it stops taking offers and finishes its turn);
2. the link driver;
3. the settings source;
4. the lease adapter (five seconds, then it reports what was unfinished);
5. the enrollment store (it finishes its started operation);
6. the core database connections.

The whole close has one overall bound; what it could not finish is logged by name. The collaboration runtime's shutdown has no overall timeout today; this step does not add one to the rest of it.

### What a person sees

Nothing new in this step except the log. A status view ("is this Mac enrolled and connected") and the enroll command are the next slice, W3b: the enroll command's adapter exists and no command calls it.

### Not in W3

The tools to send and read (W4); handing a message to its agent (W5); the enroll command and the status view (W3b); naming a project at session start (the owner's R7 and R8; a contract change with central).

### Proof

- The link supervisor's table as tests, and one generated-history test over its events (enrollment appears, is replaced for another pair, ends; signal and detector in either order; close at any point): at most one driver exists at a time; no driver exists for a pair other than the stored active one; after close nothing is running.
- A production-wiring test using the route the existing Host fixtures use: a real Host with a real core database and an enrollment installed in it, against the real central of the network-test fixture: the link is welcomed; a message put in the outbox reaches central at its mark; a message offered for a session the Host really has is kept; one for an id that exists nowhere is refused "no such session". And the Schema Lead's two wrong wirings, each failing: a fresh holder; a separate generation gate.
- Shutdown: with a write held, close completes within its bound and names what was unfinished; reopening finds the outbox and inbox intact.
- An unenrolled Host: nothing dials, the status says not enrolled, and the rest of the Host is unaffected.
- A call from central on a Mac that listed none: the typed refusal is sent and the link stays up.

**W3, item 5, made precise (the Schema Lead's source check of central's pull request 397).** There are two separate ways a call from central ends the Mac's link today, and each needs its own proof: a well-formed call of a kind the Mac's decoder does not know (it surfaces from the decoder as an unknown typed call, with its correlation), and a known kind the Mac did not list (it reaches the call dispatch). For both, the Mac answers on the same attempt with the existing refused / unknown-call reply and keeps the socket; ordinary messages are then shown still working on that same socket. The capabilities frame is sent once after each welcome, listing exactly the handlers installed, and again on a replacement connection.

## W3, revision 2: after the one plan review (23 November; seven findings, all accepted; review at `tmp/2026-11-23-w3-host-wiring-plan-review/review.md` in the Mac Lead's worktree). This section governs over "W3 in full" where they differ

The first plan was wrong in four places that matter: a replaced driver cannot use the lane custody already holds; "an unenrolled Host does not dial" is weaker than the owner's rule that it starts nothing; the close order waited on a live socket and promised bounds the pieces cannot give; and the capabilities frame would have dropped the link against the central that is on main.

**R2-1. The unit that is replaced is the whole link unit.** One driver, its one lane, and the custody worker that holds that lane are built together and stopped together. The lane's channel ends are consumed by the driver and cannot be given to a new one, so custody is never kept across a driver replacement. Each unit opens the outbox and inbox again on the same database; what was in them is what the new unit finds.

**R2-2. Nothing of the message system runs without an active enrollment.** With no enrollment, an ended one, or a store that cannot be read, only the metadata observer runs. There is no custody, no outbox admission and no driver. The handle the tools will use (W4) is a stable front owned by the message-system crate: it forwards to the running unit, and when there is none it answers with a typed "this Mac is not enrolled" or "the link is restarting"; it never queues.

**R2-3. One authority selects the organization and sign-in deployment: the supervisor, from the row's metadata.** It owns the change signal and the 15-second read. The settings source inside a unit serves only the pair it was built for and never selects one; what it publishes for another pair (W2-13) is the fenced interim until the supervisor replaces the unit.

**R2-4. The supervisor's states**, each build tagged with a generation so that a late completion or a late task exit from an older generation is ignored:

| State | Event | Next |
| --- | --- | --- |
| Observing: no enrollment, ended, or read failed | metadata read succeeds with an active enrollment | Opening(generation, pair) |
| Observing | read fails | Observing; read again after five seconds |
| Opening | the unit is built | Running |
| Opening | a different pair or an ending is observed before it is installed, or close | discard the build; Quiescing, or re-evaluate |
| Opening | a piece fails to build (store, address) | Observing; try again after five seconds |
| Running(pair) | metadata shows a different pair | Quiescing, then Opening for the new pair |
| Running | same pair, new enrollment key or a rotated credential | stay; the unit's own settings and lease handle it |
| Running | the enrollment ends | stay; the driver shows the ending and does not redial; a later active enrollment for the same pair is taken up by the same unit's settings, for another pair by a replacement |
| Running | the driver or custody task exits on its own | Quiescing, then re-evaluate from metadata |
| Running, credential unreadable (Keychain locked, does not decrypt) | | stay Running; the lease answers unavailable and is retried; the status says so truthfully; never shown as "not enrolled" and no key is created for it here |
| any | close | Quiescing → Closed |

**R2-5. Closing a unit, in this order.** (1) The front stops forwarding. (2) The driver is stopped first, so nothing waits on a live socket: writes and receipts in flight become what a dropped link makes them (durable rows the next unit recovers). (3) Custody's task is stopped and joined, with its offer taker; when it has been joined it holds no inventory and no store. (4) The settings source. (5) The lease adapter (five seconds, then its unfinished list). (6) The enrollment store. The whole has one bound. If custody cannot be joined within it, that is reported by name and the collaboration runtime's own shutdown will fail on its still-shared provider store exactly as it does today for any leaked owner; this step does not hide that with a forced close. Partial start-up failures use the same path.

**R2-6. What a rebuild of the collaboration runtime means for messages: a dropped link plus a restart of custody, nothing more and nothing less.** The message system stays inside the collaboration runtime. It is rebuilt when the Codex app-server's schema digest changes (including appearing or disappearing) and when the Host itself is replaced; it is not rebuilt when the app-server is merely down or comes back with the same digest. On a rebuild: a write that was sent and whose answer was in flight is found as sent, asked about at central, and can end "not confirmed" although central took it, with the answer shown when learned; a receipt central applied but had not confirmed is sent again from the stored decision; an offer not yet kept is offered again by central inside its own window and can expire if the rebuild outlasts it; minute positions, live command replies and notices held in memory are gone. Every one of these is already what a network drop does, and the rules for that are the owner's. The third placement the review names (only the connection at the Host's lifetime) is not taken: it still restarts custody and adds a second lifetime to reason about.

**R2-7. The key guard of S3-5 is withdrawn.** The Host starts its owned Router child, which runs the older credential migration and opener, before the collaboration runtime exists, so "the enrollment key is obtained before the older opener runs" cannot be arranged without reordering the Host's start or teaching the Router child about the machine row. The case it guarded is the one already accepted in the storage plan when the cross-process lock was withdrawn: the key is missing while a sealed enrollment exists. That enrollment was already unreadable; a key created by the older opener leaves it reading as "does not decrypt", and the remedy is the same. No code is added for it.

**R2-8. Calls from central wait for central.** The capabilities frame and central's gate (contract C5) must be on main before this step's link is enabled; a Mac that sends the frame to a central without it is disconnected on every attempt. The frame is written by the link's own ordered write path after every welcome, before the lane is published as ready, listing exactly the handlers installed (none, in this step). Both refusal branches are proved with a deliberately injected call, and a real message is shown to succeed on the same socket; and with owed calls at a real central, a Mac that listed none is sent neither kind.

**R2-9. Inputs.** The builder's first step is to pin, from the code, where each input comes from (the private root and secret root from the Host's coordination paths; the Fleet machine id from the core database, which is not the collaboration service id; the holder and terminal registry, which are local variables in the composer today) and to report anything the composer cannot supply before writing code.

**Prerequisites, in order:** W2 on main; central's C5 on main; then W3.

**Proof, added to the first list:** a whole-unit replacement with a command, an offer and a receipt after it; a real schema-digest rebuild forced at each of the three moments in R2-6, and app-server downtime and a same-digest return shown NOT to restart the link; first read failing then recovering; a locked key then recovering; a build for one pair overtaken by another before it is installed; a driver exiting on its own; an ended enrollment followed by a new active one; an unenrolled Host with a send attempted (typed refusal, nothing stored).

## W3 status after its one confirmation (23 November): NOT READY TO BUILD

The confirmation (`confirmation.md` beside the review) closed two of the seven findings outright (the whole link unit; the calls contract as a prerequisite) and left five open in part. They are not wording: revision 2's state table promises outcomes today's types cannot deliver, and its close order is an order, not a protocol. Two rounds of prose have not been enough, so the next step is not a third round of prose.

**What happens next, in this order.**

1. **The supervisor as types and a pure reducer, before any wiring** (the owner's rules: types first; lifecycles are explicit state machines; every state machine gets a generated-history test). A new crate `switchboard-message-system` containing only: the states, the events (metadata observations with their public reasons; a build finishing or failing, tagged with its generation; a task exiting on its own; a quiesce step finishing or timing out; close), the effects (start a unit for a pair; stop and join a named piece; withdraw or publish the front with its typed reason; schedule a read), and the reducer. No I/O, no Host. The confirmation's open points are settled there, each as a transition with a test: what Running does on an ending, an empty row and a failed read; a parked driver and a same-key newer generation; who owns and joins a partly started generation; what Quiescing does with a further change, a timeout and close; whether a new unit may start while an old one has not been joined.
2. **The close protocol as part of that reducer**, including the case the confirmation names: custody's offer taker is joined only after custody's own loop returns, so a timed wait that is dropped leaves a child unjoined.
3. **What a rebuild loses that a network drop does not** (the confirmation says revision 2's "every one of these is what a network drop does" is false for work custody owns in memory). That list is read from the confirmation's section 4 and, if any item is behaviour the owner has not already ruled on, it is put to him as one decision with the list in front of him.
4. **One small repair outside this step, on its own branch:** the older secret-store opener publishes its store identity with a replacing rename and writes a new marker before checking for existing encrypted files. Beside the enrollment path's create-if-absent publication (S3-20) that can switch which Keychain item a root selects on a first start. Both paths adopt the create-if-absent winner. R2-7's withdrawal of the key guard stands for the stable-identity case only.
5. **Inputs and what reaches the Host's log** are pinned by the builder's step zero, as R2-9 says, with the private roots' missing-input behaviour stated.

Prerequisites are unchanged: W2 on main; central's calls contract on main.

## W3, decisions taken from the rest of the confirmation (23 November, 16:15 EST), before the reducer slice is commissioned

**R3-1. A Mac never changes organization or sign-in deployment in place. This removes a whole class of the open findings.** The confirmation's most serious point: revision 2 let the supervisor replace the link for "a different pair" while reopening the same database, and the outbox and inbox rows carry no organization. Messages written under organization A would then be sent, and inbox rows shown, through organization B's link. The owner already ruled on this, 20 November: "a machine cannot move to another organization"; "you get rid of the machine then reregister. organizations are silos"; kept "only by the Router". The small reading, which needs no new column and no mechanism between organizations:

- installing an enrollment is **refused** when the Machine's row already holds an enrollment, active or ended, for a different organization or a different sign-in deployment. The refusal is typed and says the machine must be removed first;
- "removing the machine" on the Mac is one explicit command (in W3b, with the enroll command) that deletes the Machine's core database: its identity, its enrollment, its outbox and its inbox. The next start creates a new Machine. Nothing of the old organization can then travel under the new one, because nothing of it exists;
- so the supervisor has **no "different pair" transition**. A stored enrollment for another pair than the one a running unit was built for cannot occur; if metadata ever shows one, that is a fault that stops the unit and is reported, not a rebuild.

This is built from the owner's words and is shown to him on his page as such. It is his to overturn: the cost he bears is that changing organization discards messages still waiting on that Mac.

**R3-2. The front.** It is stable across unit replacements inside one collaboration runtime and is rebuilt with the runtime. It selects the unit at one atomic admission point; a call accepted by a unit stays with that unit; a call that races a unit's retirement gets the typed refusal, and a write that was enqueued and whose reply was lost keeps custody's existing "uncertain" answer with its request id. It refuses only when no unit exists (not enrolled; ended; metadata unreadable; restarting), never merely because the socket is down: a unit with its link down still takes writes into the outbox, as custody does today.

**R3-3. What a rebuild of the collaboration runtime loses beyond a link drop**, from the confirmation's section 4, to be shown to the owner as one list when the reducer slice is designed, since it is behaviour: (a) an offer already delivered to the Mac whose session lookup was deferred is dropped with custody's in-memory retry map and depends on central offering it again inside its window; (b) an answer or a "definitely not sent" that the link had already checked but custody had not yet written is forgotten, so that write is treated as possibly sent and can end "not confirmed"; (c) a tool request in progress is aborted. Each is bounded and none loses a stored message. The choice is to accept them for a rare event or to make custody's stop drain those three first; the reducer slice is designed for the second if it is small, and the list goes to the owner either way.

**R3-4. Close.** The reducer owns the join of every piece it started, including custody's offer taker, across normal close, a failed start and a task that exits on its own. An enrollment-store operation still running at the bound is not "closed": the result is a typed timeout that names it, the old unit's owner is kept until it settles, and no new unit is opened for that enrollment while its retirement fence has unsettled entries. The supervisor releases its inventory inputs on final close so the collaboration runtime's own store close can succeed.

**R3-5. Proof home.** The production-wiring test goes through the real composer with test-only Keychain, transport and trust inputs, in the Host's own test tree; the builder's step zero pins the exact fixture seam (the existing network fixture hand-feeds settings and a fake session directory, so it cannot be reused as it is). The two wrong-wiring controls use distinct recipients: one present only in the holder, one only behind the live gate.

**R3-6. One thing must outlive a rebuild, for later (the Schema Lead's source note, `del-02-source-notes.md:438`).** The contract with central says the Mac writes a parent's approval notice at most once in a process's life. A rebuild of the collaboration runtime happens inside the same Host process, so the memory of which (request, destination) pairs were already written cannot live in the unit or in the collaboration runtime; it lives at the Host process's lifetime and is handed to each new unit. W3 lists no calls, so nothing is built for this now; it is a lifetime the reducer's types must leave room for, with no new store. His note also confirms R3-3(a): a socket drop keeps the deferred offers, a new custody instance needs them offered again.

## W3, the supervisor's machine as ruled before it is written (R4, 23 November 17:20 EST; governs over R2 and R3 where they differ)

The builder read the plan against main `16d15a9ec` and returned eight groups of undecided transitions. Rulings, aimed at the smallest machine that is safe, with clocks, joins and I/O outside it:

**R4-1. Losing the enrollment.** Empty or ended, observed while opening or running: the front is withdrawn at once with the true reason and the unit is quiesced. A metadata read that fails is not loss: while opening or running it changes nothing and a read is scheduled after five seconds; only while observing does it set "metadata unreadable". R2-4's "ended → stay" is withdrawn.

**R4-2. Another organization or deployment.** The first active pair the machine observes is pinned for its life. A later active enrollment for a different pair is a fault: front withdrawn, unit quiesced, terminal `Faulted`, left only by close. Recovery is the owner's rule: remove the machine.

**R4-3. Who owns a build.** Starting a unit transfers the obligation for all its pieces at once; the machine always asks for each piece to be stopped and joined, and the shell answers "joined" for one that never started. A failed or overtaken build quiesces; afterwards the machine observes again with reason "restarting" and reads afresh after five seconds; a unit opens only from a fresh active observation.

**R4-4. Order of observations.** Each observation carries a read id assigned when its read starts; an observation not newer than the last applied is ignored. While quiescing, an active observation never opens; after the last join a fresh read is requested. One timer: at start read now; after an applied observation, 15 seconds; after a failed read, five.

**R4-5. No health in this machine.** Running is a generation and a pair; the front depends only on whether a unit exists. Link, credential and parked-driver health belong to the later status view. Any piece exiting on its own quiesces the whole unit. A new enrollment for the same pair is the unit's own business. **Named limit:** the same enrollment at a newer generation behind a driver that has parked on an ending is not recovered until the unit restarts.

**R4-6. Stops that time out.** Each stop carries its budget; the shell reports joined or timed out; the machine owns no clock. After a timeout the machine goes on to the next piece and remembers the piece as outstanding. An ordinary quiesce stays quiescing until every outstanding piece has reported joined: no new unit while an old owner is alive. On final close, pieces still outstanding give the terminal "closed with outstanding", naming them. Enrollments whose ending the lease adapter could not make durable are remembered for the machine's life and an active observation for one of them is treated as ended.

**R4-7. The enrollment store lives as long as the machine, not the unit.** A unit is the driver with its lane, custody, the settings source and the lease adapter, stopped in that order. Final close then stops the enrollment store and last releases the inventories it was given. Close overrides any state at once and a second close does nothing.

**R4-8. The three rebuild losses stay out of the machine** until the owner has seen the list (R3-3): custody has one stop step and no drain.

**What the wiring slice must add, found by reading the pieces as they are:** a join for custody's offer taker that the supervisor can own; an atomic select-and-admit for the front (copying custody's handle out and sending later can admit on a retired unit); a lease close that takes the supervisor's cutoff and returns the unsettled enrollments in a form the machine can hold; a bounded, named close for the enrollment store; and the enrollment store refusing an enrollment for another organization or deployment (R3-1 is not enforced on main: replacement checks machine and generation only).

Central's half of the calls contract is on main (`d5e3a229d`, pull request 397); the Mac sends nothing of it yet.

**R4-9. Reads are asked for by the machine (replaces R4-4's read id).** The builder found that a read begun while quiescing could return after the last join and be taken as fresh. So every metadata read is an effect of the machine carrying a token it issues in increasing order; the observation echoes the token; only the observation for the latest token is applied. The store's change signal is an event the machine answers with a read. A read in flight across a drain carries an older token and is ignored by construction; the shell needs no rule of its own. After a drain caused by losing the enrollment the state keeps that true reason; "restarting" is only for a failed or overtaken build and for a piece that exited on its own. Stop budgets are typed inputs; a piece that settles after "closed with outstanding" is removed, and the state becomes "closed" when none is left.

**R4-10. True reasons at the front, and no tight restart loop (Mac Lead, 17:26 EST 23 Nov, from reading the reducer at `f9e59c625`).** The reducer answered "restarting" in four places where it is not true, against R4-9. The refusal a caller sees is a closed set with one more member each for: the unit is starting for the first time or again (`Starting`, while opening); this machine's stored enrollment is for another organization or deployment (`EnrollmentMismatch`, while quiescing for that fault and in `Faulted`); the message system is shutting down or has shut down (`ShuttingDown`, while closing and in both closed states). "Restarting" stays only for the drain after a failed build or a piece that exited. A caller told "restarting" retries; a caller told "mismatch" or "shutting down" must not. And: after a piece exited on its own, the fresh read is asked for after five seconds, as after a failed build, so a piece that dies at once cannot spin the unit.

## W3 supervisor after its one code review (23 November, 17:37 EST; seven findings; review at `tmp/2026-11-23-message-system-supervisor-review/review.md` in the Mac Lead's worktree). These govern over R4 where they differ

**R5-1 (finding 1, accepted).** Starting a unit carries the enrollments this machine has fenced for its life (`retired_enrollments`), so the unit's own settings source and lease owner refuse them without waiting for the supervisor's next read. The reducer keeps its own check.

**R5-2 (finding 2, accepted in a smaller form).** The lease adapter's stop report does not get an "unavailable" member. Instead its list is defined as the pending entries of the owner's retirement fence read by the executor at the join, not the worker task's return value; the fence is shared memory the adapter already holds, so a worker that died without its report still yields the list. The wiring slice must prove that with a worker forced to exit after a pending retirement. A member that can never be produced is not modelled.

**R5-3 (finding 3, accepted).** The five-second wait after a failed build or an exited piece is a phase of observing that holds its read token: a change signal during it is coalesced and does not replace the token or the delay; the phase ends only on that read's answer or on close.

**R5-4 (finding 4, accepted, without a new "stopping" reason).** Before the first read the front says `AwaitingFirstRead`, not "not enrolled". During a drain caused by losing the enrollment, a later read that says empty or ended updates the reason shown; a later read that says active for the same pair changes it to "restarting", which is then true. Mismatch and shutting down dominate. The cooldown of R5-3 is independent of the reason shown.

**R5-5 (finding 5, accepted).** The enrollment store ending on its own is its own event with no generation. The machine reports the fault, then does exactly what close does: front "shutting down", unit stopped in order, store reaped, inputs released. A dead store is not a failed read.

**R5-6 (finding 6, accepted, first form).** An event that is stale (older generation, older read token, a join for a target not being joined and not outstanding) is `TransitionError::Stale`; an event that cannot apply in a state is `NotAllowed`; neither changes state or emits effects. A repeated close stays a successful self-edge and is declared. The crate runs state-machine-core's own transition checker, unmodified, over the full table.

**R5-7 (finding 7, accepted).** The generated-history model computes the expected front, the pinned pair, the read phase and cooldown, and the ordered stop queue with exact budgets from the input events alone, and compares the reducer's effects to it; the close tail is bounded by the five stop slots plus the timed-out set. Four more wrong builds: front published before the matching build finished, wrong stop order, restart on a change signal inside the cooldown, a dropped late join.

**R5-8. The reviewer's wiring table is accepted as requirements of the wiring slice**, added to the five already listed: one retained join group for custody's worker and offer taker; the settings source applies the carried exclusions and its run future is joined; the lease adapter's "joined" waits for its children's owners and carries the fence snapshot (R5-2); enrollment-store close keeps its receipt across the deadline; one absolute cutoff for final close with each piece's budget clamped to what remains; releasing inputs leaves outstanding owners reachable. The ended-row deployment the table names is already in build as its own lane (ended document carries the deployment; an older ended document without one is typed corruption, clean start).

### W3 supervisor after its one confirmation (23 November, 17:54 EST; the seven closed or narrowed, three left; `confirmation.md` beside the review). All three accepted; the Mac Lead verifies the corrections himself, there is no further review round

**R6-1.** The lease adapter's stop result is `TimedOut` or `Joined { unsettled_retirements }`: the list exists only on a join. A timeout carries no retirement information; the late join supplies the lifetime exclusions before the post-drain read.

**R6-2.** Authority to deliver work is separate from ownership for joining. A build result counts only while opening; an exit starts a drain only while opening or running; a result from a generation that was issued and has passed that point is stale, from one never issued is not allowed. A read token is retired when observation stops: an issued token is stale from then on, a future token is not allowed. A change signal in a state that does not observe is an inapplicable notification the executor consumes without treating it as a fault.

**R6-3.** The first autonomous exit of the enrollment store is reported as a fault exactly once while the store is still owed, including after close has begun, where it changes nothing else (current join, outstanding set and order are kept). A repeat, or one after the store's join is settled, is stale.

## W3 wiring: rulings on the builder's step zero (R7, 23 November 19:02 EST). Step zero is at `tmp/2026-11-23-message-system-wiring/step-zero.md` in the worktree `codex-router.feat-session-start-machine`, read at main `fe4ebe09b`

**R7-1. Crates.** The executor crate is `switchboard-message-executor`. It owns the unit's tasks, runs the machine's effects and holds the front's admission gate. The Host constructs it with its inputs, keeps it for the collaboration lifetime and closes it. Its event loop ends at `Closed`, never at the machine's "terminal" flag.

**R7-2. Four pull requests, not three.** (1) The Mac half of C5 alone: it touches the link wire and nothing else. (2) Piece ownership: custody's retained group and reserve-then-commit admission, lease stop-by-cutoff and join with the fence snapshot, settings exclusions, store request-close, join and exit observation. (3) The executor. (4) Host composition with the production-wiring test and its two controls.

**R7-3. No exit callbacks passed into the lower crates.** The proposal's `on_exit` parameters on custody and the lease source are not taken: a piece does not call back into its supervisor. The executor observes each piece's join itself and revokes admission then. The one place admission must close at the same instant as the piece dies is custody's queue, and that already happens: a closed command channel makes the reservation fail. If the builder can show an interleaving where a caller is told "accepted" by a dead unit without the callback, it brings that interleaving and the ruling is reopened.

**R7-4. Budgets and the tie.** Typed constants in the executor: driver 5 s, custody 5 s, settings 2 s, lease 5 s, enrollment store 5 s. Final close has one absolute cutoff fixed when final close first begins (explicit close or the store dying) and never moved; each piece's budget is clamped to what remains; the total must fit inside the Host's existing shutdown bound for the collaboration runtime, which the builder pins from code and reports before choosing the number. A join already recorded at the cutoff wins; otherwise it is a timeout and the late join is kept.

**R7-5. A rebuild with an owner still outstanding.** The old close continuation stays on the collaboration lifecycle; the shutdown boundary returns a typed "outstanding" result; no second executor is started while an old owner or the old enrollment store is alive, however long that takes. If the process must exit first, it exits: the owners die with it and the Host records the typed outcome. Cost, for the owner's page: after a Codex schema change, if one piece hangs in its stop, the Mac sends and receives no messages until it lets go or the Router is restarted.

**R7-6. Roots and a start that cannot happen.** A missing root is created private by the root's existing owner; an existing root with unsafe permissions is a typed start error and is never repaired silently. When the message system cannot start, the rest of collaboration stays up and the front the tools hold refuses with one more reason, `CouldNotStart`, carried by a front the executor crate can build without a running machine. The Host logs the closed error class; the status view shows it later.

**R7-7. The front under load and during retirement.** A call waits for queue space while its generation is live, is woken at once when that generation retires and then gets the current typed refusal. A call accepted by a unit stays with that unit; a call refused by an older generation is never replayed into its successor. When a ready permit and a retirement race, retirement wins.

**R7-8. C5 before Welcome.** The typed refusal of a call the Mac does not handle is sent only on an admitted socket. Before Welcome, a call of either form stays the phase fault it is today. The Central Lead is told, since it reads on the contract.

**R7-9. Fenced enrollments and what is logged.** An excluded enrollment gives no settings binding and the existing "enrollment ended" lease failure, with no new retirement attempt. The Host logs a closed fault class, the phase or piece, and counts: no payload, bearer, address, identifier from metadata or raw error. No new operator signal in this slice.
