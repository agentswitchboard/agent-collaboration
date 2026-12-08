# DEL-07: the types the harness traits name, then the traits

Written 22 November 2026 by the Mac Lead; third revision the same day, after its one full review and its one confirmation (fail, 3; all taken; I checked the three corrections against the confirmation myself, no further round)
(`tmp/2026-11-22-del-07-types-plan-review/review.md` in the Mac Lead worktree: fail, 6; all six taken).
It replaces the order in `../del-07-provider-interface.html` ("The work, in an order ...") and supersedes
`del-07-steps-1-2-plan.md`, because the owner ruled that types and traits come first as compiling code
and chose a small crate that holds only the trait and its types (D26, D33). The design page still decides
what each call means; where it places the ledger and the carrier in the contract crate, D33 overrides it.

Evidence, in the Mac Lead worktree under `tmp/2026-11-22-del-07-types-plan-input/`: `findings.md` (the
trial) and `splits.md` (per position: data, behaviour that stays, callers). Line references are pinned to
`6319c7684`; re-pin before relying on one. The trial's placeholders showed only that the signatures can be
written; they prove nothing about send, recovery or approval paths.

## The rule

A trait method names only declarations that hold no decision. What crosses the line is one of four
things, and each slice says which:

| What crosses | Treatment |
| --- | --- |
| An inert shared value (an identity, a stamp, a kind) | One definition, moved once into the contract crate, re-exported at its old path |
| A value that has validation or a decision attached (the input id, the authorization key, the capability report) | One shared representation in the contract crate. The existing owner keeps validation, minting and the decision, reached by a wrapper or a function in the owner's crate. Never two implementations of one check: if a slice needs two for a moment, it proves them equal over every case and removes one in the same pull request |
| An observation a harness reports, or a view the controller issues (catalogue as read, accepted settings, capabilities, stream facts) | An immutable declaration at the seam. A conversion may build a validated input for its consumer. Only the owning transition revises its own state, in its existing order |
| A command or an exact reference (open setup, prepared content, activation of one held opening) | Declared for its purpose; a reference names one held thing and is consumed once |

For every observation, view, command and reference a slice introduces, the slice's hand-back fills this
record, and its tests cover the last three lines:

- **Producer**, and the **scope** it is true for: connection, opening, run, turn, or one setting attempt.
- **When it is sampled** (the exact existing call site).
- **What fences its receipt**: the stamp compared, and by which existing transition.
- **How it is replaced or consumed**: same-run views are installed in the controller's existing order; if
  a slice would make installation asynchronous, it adds a controller-issued revision first.
- **What missing evidence means**: "not reported" is never read as "no" unless today's code already does
  so at that call site, and then the test names that as today's behaviour.

A matching stamp proves which attempt something belongs to. It does not prove the thing is still held,
and it does not order two reports of the same run.

## Crates, by stage

End state (D33): the contract crate has no workspace edge; the controller and each harness depend on it
and never on each other; the Host is the one crate that names both.

| Crate | Holds | Workspace edges, and when |
| --- | --- | --- |
| `switchboard-harness-contracts` | Declarations only: traits, and the values, observations, commands and port declarations they name. No Tokio, no clock, no controller event | none, ever |
| `switchboard-harness-shared-mechanics` (new at step 2) | Running code every harness uses and none rewrites: the carrier (step 2), the send ledger (step 8) | the contract crate; Tokio and Tokio-util as the carrier needs; `state-machine-core` from the slice that first declares a machine there (the ledger, at the latest) |
| `provider-session-machines` | Every decision | today's edges plus the contract crate |
| `acp-client-runtime` | ACP's mechanics | the two crates above; its edge to the deciding crate stays until the task loop and the last façade have moved (step 8) |
| `codex-router-host` | Builds harnesses and the controller | gains each new edge at first use |

The contract crate's ports are declarations: a consuming `Box<dyn ReservedReply<Reply>>` and an
object-safe `EventPort<Event>` over standard futures, with provider-facing facts as type arguments.
Reservation, the retirement handle, credit and the receiver are the carrier's. Each typed port maps into
the carrier's one private stamped queue; the ACP adapter maps to today's controller event without the
contract naming it. The build check enforces the stage's graph, declared and resolved, for shipping and
test graphs, including build, dev, transitive and switched-off optional edges.

## Steps

Each step is one pull request with usable callers, complete within its scope, one full review. Each
builds on the earlier ones only, with `--locked`, and passes the module-cycle ratchet without growth. The deciding code's tests pass; where a step must touch a test that
calls a moved method, the plan line for that step says how the test reaches it.

1. **Identities and setting kinds.** Pull request 357. The receipt of its final head is the pinned
   starting point for step 2.
2. **Reply and event ports, and the real carrier behind ACP's typed adapters** (`splits.md` 11, 12).
   Delivers: the typed reservation bound to its original address and fact; admission and refusal;
   writer-state enums (full, stopped).
3. **Settings.** In this order: connection model descriptors (connection-scoped, validated at the
   existing decoder, ordering, ambiguity and the session-over-connection precedence kept, invalid when
   the connection changes; not a complete model list); the opening readback taken after replay has been
   drained and applied, with the two restore replies (mode, Fast) and late old-attempt readback kept as
   separate typed replies; then the accepted view the controller publishes, a separate type from the
   opening catalogue with its own installation rule, retired with its route. Delivers also: the catalogue
   request and result with scope and completeness evidence; requested versus observed settings; exact
   setting-change attempts; and the completion of one explicit setting change with its evidence tags,
   beside the two restore replies (its reserved reply is wired in step 5). Today's Auto result is characterised as today's behaviour; authority on the
   new path comes from the approval system.
4. **Input id, then neutral submission, then steer; capabilities at the preparation seam** (`splits.md`
   4 to 7). One exact input representation; the wrapper stays at today's validation, Serde and minting
   boundary; the domain (non-empty, at most 4,096 bytes, no NUL, exact byte equality) is kept. Content is
   projected in exact block order with compact intent and skill selections before provider preparation;
   one staged, provider-prepared value is kept at the exact input address and taken under the existing
   authorization; unsupported content is still refused before admission. Capabilities keep their four
   scopes apart (connection evidence, session response, the report accepted at setup, the controller's
   projection). Delivers: separate prompt, exact-steer and queue intents with typed replies in which
   received, running and applied are independent.
5. **The authorization key and the demand query** (`splits.md` 8). One five-field key; one
   route-eligibility implementation, on the protected take path, under the same lock. "Still wanted" is a
   scoped one-use query to the current requester, evaluated under that lock after writer room is reserved
   and before Taken is recorded. Cancel keeps its separate drain and send path and its immediate
   withdrawal on writer failure. Delivers the types that depend on nothing later: the key, `StillWanted`,
   `SendResult` and its reasons, `TakeBackResult`; and wires the explicit setting change's reserved reply
   to its exact authorization, distinct from writer custody and from an unsolicited settings
   observation. `Work` is NOT declared in the contract here: its prompt case names the approval context,
   so it stays inside today's call path until step 9. The follow-up tests that call the route check reach it through the wrapper named in
   the pull request.
6. **Everything a harness streams back that needs no approval** (`splits.md` 13). Items and text
   updates, observed input and turn facts, setting and capability observations, skills, replay, output
   limit, run loss and connection loss, each keeping its own stamp (owner and connection envelope; run,
   captured turn or opening attempt per variant) and today's absence of native turn or input attribution.
   One ordered carrier, today's reducer fences. Load replay precedes the reserved opening reply and lands
   in the first commit; a resume claims no replay history. Run loss while closing is ignored; connection
   loss takes the close-deadline branch at once. A harness's own acknowledgement of an interrupt, where
   it observes one, is a separate fact, and nothing infers that a turn was interrupted from it. Requests
   that need an answer stay on today's path; no variant is reserved for them.
7. **Open, configure, go live, close: the types, and any facet complete on its own.** Open and
   configure setup is a command derived from the exact admitted attempt, with ACP's resolved hook and
   roots staying in ACP's private setup and the gap between "the harness gave this id" and configure
   kept. Activation is a reference to one held, prepared opening, consumed once: preparation and
   activation are bound to the same held opening by a provider-local pin or one serialized transition,
   preparation fails if the opening is gone, and a stream loss that races go-live is reported through
   the ordered ingress. Order kept: callback activation, folder setup, reader start, accepted settings,
   hub commit. Delivers: create, load and resume requests and opening facts with separately reserved
   native id and configure outcomes; history availability and loss; `Held`, `SetupReport`,
   `SetupFailed`; activate, retire, reopen; close outcomes (confirmed, refused and live, not offered,
   unknown); `CancelWait`, drain completion versus still waiting, `WaitOutcome`. A facet that is
   complete on its own (the catalogue read, if it has a real port and consumer) may be declared as a
   trait here. The full provider and binding traits are NOT declared here: they name types that do not
   exist yet.
8. **The send ledger into shared mechanics; giving up an owner; the task loop into the controller's
   crate (DEL-06's crate); the reverse edges removed; the build refusing the wrong edges.** Delivers
   `OwnerEvidence` (kept, with empty meaning nothing was sent; or unavailable) and the seal, as ONE
   step under the provider's lock: today's ACP revokes and reads, then retires routes under separate
   lock acquisitions, so the atomic seal is new work here and nothing before this step may claim it.
   Production send and give-up cut over here, with the design's V9 rows for them.
9. **The provider and binding traits, declared once, and the request policy.** Only when everything
   they name is real: the approval context in `Work`'s prompt case, the request scope for
   `set_scope`, the request key in `CancelSent`'s unanswered list, the request, answer and stop ports,
   all from the approval system's types through a projection the approval side owns; and
   `OwnerEvidence` from step 8. `RequestScope`, `ExactScope` and `CancelSent` are declared here, with
   who checks membership, who holds the native request and writes its answer once, and who then asks the
   controller to cancel. The ACP harness implements the traits, the Host calls only them, and the two
   scripted harnesses arrive. "Forward a tool" and its assertions are removed here. Serving anything
   that depends on approvals stays held until the approval system is in place. Nothing is declared
   against a placeholder.

Public session and event serialization and storage stay separate from these private facts. A public type
that is re-exported is reused only with its existing meaning and encoding; where the seam needs a
different shape it is a closed tagged projection.

## Proof, at the slice that can break it

Every required failing case is a named deterministic test that fails at an assertion under the ordinary
runner; a compile failure or a timeout does not count. Generated orders are compared with an independent
model (Hegel). Each hand-back records the checked graph and the product head.

- **Step 2, on the carrier and on the real ACP task:** full and stopped told apart; a dropped
  reservation releases its room; original stamps kept; capacity one, where a streamed event can hold the
  only slot; credit held through processing, including on error; retirement checked before enqueue and no
  recall after it; exact order of reserved answers and streamed events with a full mailbox and a deadline
  due at the same moment; shutdown, deadline, completion and command priority, and outbox, snapshot, wake
  and acceptance order, unchanged. A reservation guarantees room while the receiver lives, not
  observation after the task has shut down, and no test claims more.
- **Steps 3 to 6:** session metadata missing on a connection that advertised descriptors, and duplicate
  model ids; mode and Fast precedence and a late readback from an old attempt; same-run accepted settings
  applied in order, including an old update arriving late; unsupported content refused before admission;
  changed skills; exact-turn steer; staged bytes unchanged; the requester gone after writer room is
  reserved; at the ordered ingress, an old owner's or old turn's fact rejected, something running that
  credits no input, load versus resume, and both kinds of loss, with no attribution invented.
- **Steps 7, 8 and 9, each row at the step that cuts its behaviour over:** the design's V9 rows, each at the step that owns the behaviour: create collision
  before configure; configure failure after adoption; retire and a history gap around go-live; replay and
  live order under backpressure; exact callback scope and one write; exact cancel residuals; approval
  setup failure and clean-up after a failed offer, against the real approval seam; generated ledger
  operations over several owners, runs, inputs, sequences and targets, with these asserted by name: an
  outstanding offer conflicts across sequences; an ended same sequence still conflicts; a distinct
  sequence may follow a terminal entry; a terminal reply is given with the route gone or closing; a
  withdrawn frame is released at withdrawal (shown with a drop marker) while Taken proof survives
  retirement; the exact frame and reply at the transport boundary; all eight take steps under ACP's
  lock with a counting writer, with close, reopen and revoke forced around the reserve and setting demand
  changed after it; owner replacement through the interface and the store for kept-empty and lost proof with
  exactly one winner; the scripted "received only" and batching harnesses; the agreed real ACP journeys
  on the debug Router. The scripts prove the controller assumes nothing only ACP does. Codex and the
  Claude SDK are proven by their own work.

## What stops a step

- A slice that would change which decision the deciding code makes, or when.
- A consumer that needs to revise an observation or a view it was handed.
- A type that cannot be declared without inventing a fact a harness does not have.
- Any approval-shaped type that would have to be guessed.

In each case: stop, and tell the Mac Lead with the file and line.

## Not checked

None of steps 2 to 8 has been built. The review that corrected this plan read source and did not run
anything. The Codex app-server and Claude SDK columns of the trial are design readings.
