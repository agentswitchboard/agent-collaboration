# Research ledger: demand and deltas for the session stream (4 December 2026)

Researcher: the Lead (claude-local b6c5a046). Started about 17:20 ET after the owner invoked the research practice.

> Correction of clock times, added 17:55 ET: the times given in section headings below as "about 17:20", "17:45", "18:20", "18:45" and "19:00 ET" were the Lead's guesses and are wrong. The whole walk ran between about 16:45 and 17:30 ET on 4 December. The order of the sections is right.

**Informs:** what a position, a "complete up to here" mark, a delta and a demand statement must be in the session stream, so the session path page can be organised around one idea.
**Does not decide:** the transport (settled: QUIC, streams and datagrams), a library to adopt, or the design itself.

Claim classes: OBSERVED (I read the line or ran it), SOURCE (a document says so, quoted), MEMORY (from saved research, not reopened now), INFERRED (mine), UNRESOLVED.

## Q1. TanStack DB: how does a view's query become demand for loading?

Source classes walked: repository architecture (DeepWiki), current web and docs (primary blog, RFC, docs).
Queries, verbatim:
- DeepWiki `TanStack/db`: "How does query-driven sync work? Explain the collection syncMode options (eager, on-demand, progressive): what each loads and when. When a live query has where / orderBy / limit, how are those predicates passed to the collection's sync layer (loadSubset or similar), how does a growing limit or pagination request more data, and how are overlapping subset requests deduplicated? Name the source files and functions."
- Tavily search: "TanStack DB query-driven sync on-demand progressive syncMode loadSubset"
- Tavily extract: https://tanstack.com/blog/tanstack-db-0.5-query-driven-sync and https://github.com/TanStack/db/discussions/676

Findings:
- SOURCE (TanStack blog, "TanStack DB 0.5: Query-Driven Sync"): "a collection shouldn't dictate what data loads. Your queries should." "A collection defines the schema and security boundaries for a data domain. Your live queries define which subset of that domain to load right now."
- SOURCE (same): three modes. Eager: "Load entire collection upfront." On-demand: "Load only what queries request." Progressive: "Load query subset immediately, sync full dataset in background."
- SOURCE (same): growing a window loads only the new part: page 1 `limit=10&offset=0`, page 2 `limit=10&offset=10`, "NOT: GET /api/products?limit=20". "Already-loaded rows are reused; only the new window crosses the wire. The collection tracks which predicates it has already satisfied and only fetches the delta."
- SOURCE (same): the same query in two components gives "ONE network request"; "TanStack DB compares predicates across all live queries and deduplicates requests automatically."
- SOURCE (RFC, discussion 676): the subscription calls `loadSubset()` with the query's predicates; if the subset is already loaded it "returns `true` immediately" and the query "executes completely synchronously" with no loading state. Progressive: "Both subset loading and background sync race—whichever completes first wins"; "If background sync completes first, pending `loadSubset()` calls can abort and return early since data is already present".
- SOURCE (PowerSync announcement for its TanStack DB collection): "When the query is deregistered, rows that are no longer needed by any active query are evicted."
- SOURCE via DeepWiki (generated summary, not opened in the repository): `subscription.ts` builds `LoadSubsetOptions` from where, orderBy, limit, offset and a separate cursor; `CollectionSyncManager.loadSubset()` forwards them; `setWindow({offset, limit})` changes an ordered query's window.
- UNRESOLVED: how progressive mode is implemented, and the exact key used to match overlapping demands (DeepWiki said its excerpts did not show either). Not searched: whether TanStack DB has any priority among demands or any fetch-ahead beyond the requested window (`preload()` exists; not read).
- Null results: none.

## Q2. The differential concept

Source classes walked: current web and docs (primary paper, crate README, book, Materialize engineering posts).
Queries, verbatim:
- Tavily extract: https://timelydataflow.github.io/differential-dataflow/ , https://github.com/TimelyDataflow/differential-dataflow , https://timelydataflow.github.io/differential-dataflow/chapter_a/chapter_a_3.html
- Tavily search: "differential dataflow updates (data, time, diff) frontier "no more updates" compaction arrangement explained"

Findings:
- SOURCE (McSherry, Murray, Isaacs, Isard, "Differential dataflow", CIDR 2013, via search excerpt of the paper PDF): the difference trace "can be thought of like a (partially ordered) log of updates that have occurred so far. If we know that no further updates will be received for any versions t < t0 then all the updates up to version t0 can be consolidated into the equivalent of a checkpoint".
- SOURCE (differential-dataflow README): records have the form `(data, time, delta)`; a departing record has a negative delta; "it only does work where changes occur". When "timestamps are totally ordered ... we can use a much simpler implementation".
- SOURCE (Materialize, "Building Differential Dataflow from Scratch"): "A frontier of X indicates that more difference collections may be received/sent at all versions in the set [X, infinity). Equivalently, a frontier of X indicates no difference collections may be received/sent at any version less than X." Frontiers are what allow compaction of versions the frontier has passed.
- SOURCE (Materialize, "Upserts in Differential Dataflow"): differential updates are `(data, time, diff)` triples; an upsert source supplies `(key, opt_val, time)` instead, and the operator looks up the key's current value to produce the retraction itself.
- SOURCE, secondary (a 2026 explainer blog; weaker): a single ordered source needs only an integer for time; a partial order with one frontier per source is needed once there are several independently progressing sources.
- The paper PDF itself was read only through the search excerpt, not in full. Gap.

## Q3. What OpenCode already does

Source class: local code, vendored at `agentswitchboard-tui/vendors/opencode/packages/`. All OBSERVED by me on 4 December.
- `core/src/bus.ts:22-50`: one sequence per aggregate (a session), kept in `EventSequenceTable`; `:68-73` every durable event carries `{aggregateID, seq, version}`.
- `core/src/bus.ts:160-171` and `:829-872`: `log({aggregateID, after, follow})`. It subscribes before reading, reads every event with `seq > after` in order up to the latest sequence captured at the start, emits one `log.synced` marker carrying that sequence, then, with `follow`, keeps reading as new events are committed.
- `core/src/bus.ts:134-135`: the live subscription is "Volatile live channel: every event published from now on, nothing before or across a disconnect. Consumers that need reliability combine it with `log`."
- `server/src/handlers/session.ts:598-606`: the log is an HTTP route, `session.log`, with `after` and `follow`.
- `schema/src/session-event.ts:408-431`: text `Started` is durable, `Delta` is ephemeral, `Ended` is durable. Comment at `:419`: "Stream fragments are live-only; Text.Ended is the replayable full-value boundary." The same pattern holds for reasoning (`:446-470`), tool input (`:492-512`) and a further delta at `:610`; tool `Progress` is ephemeral (`:536`). `UsageUpdated` is ephemeral (`:172`).
- `client/src/solid/data.ts:1092-1099`: the client applies a text delta by appending (`text.text += event.data.delta`) and replaces the whole text at `session.text.ended`. So a lost delta leaves text missing until the end record, and a repeated delta doubles text.
- `client/src/solid/data.ts:1-4` and `:2210-2213`: "Reconnect invalidates cached reads"; whenever the connection is not `connected`, every cached read is invalidated.
- Null result: in `client/src/solid/data.ts`, grep `durable|\bseq\b|aggregateID|session\.log|after:` finds no use of an event's sequence for ordering, dropping repeats, finding a gap or resuming. In `tui/src`, grep `durable|\.seq\b|session\.log|log\.synced|after:` finds the log route used only in `component/devtools-bar.tsx:165-166`.
- Not searched: other packages that might consume `session.log` (the `app` package, plugins). The helper `research-ordering` is covering this.

## Q4. Ordering: is one counter per session enough?

UNRESOLVED. Evidence so far: for a single ordered source an integer is enough (Q2). The helper `research-ordering` is walking where two sources must be ordered against each other and the primary sources on Lamport and hybrid logical clocks. To be verified by me on return.

## Q5. Agent Studio's demand lanes

MEMORY (saved investigation of 4 December, `evidence/2026-12-04-session-path/research/priority/REPORT.md`, whose anchors I opened then): lanes foreground, active, visible, nearby, speculative, idle; only selected and visible interests reach native; look-ahead constants are defined and used nowhere outside the policy file; four places decide order; a request's lane is fixed when it opens; work that left the view is skipped, not cancelled, and can hold all 12 positions; every content open waits for the latest interest commit. Not reopened in this walk.

## Supported answer so far, and its limits

1. The concept the owner named has three parts, each in a primary source: the view's query is the demand and decides what loads (TanStack DB); changes travel as ordered updates and a frontier says what is complete (differential dataflow); deltas before the frontier can be folded into one record (same).
2. OpenCode already implements the second and third parts on its server: an ordered log per session with `after` and `follow`, a `log.synced` mark, live-only deltas beside durable full-value records. Its client uses none of it: it ignores positions, appends deltas blindly and re-reads after any disconnect.
3. INFERRED (mine): "how much the gateway holds" is the on-demand to progressive range of one rule, with fetch-ahead as a wider window; it is not a separate decision. And because OpenCode's client appends deltas blindly and ignores positions, exact-once ordered delivery to it, and resuming by position, have to be done on our side of it.
4. Limits: TanStack's own priority or fetch-ahead behaviour not read; the CIDR paper read by excerpt only; Q4 open; nothing here is measured.

## Additions after the helper's parts 1 to 3 (about 17:45 ET). Each anchor below was opened by me.

Correction to Q3: OpenCode's ordered log does not hold event contents on a stock local server.
- OBSERVED `core/src/bus.ts:189-190, 214`: `persist` ("Retain durable event payloads for historical log reads and replay") defaults to false. The inserts into the event table are behind `if (persist)` (`:338, 381, 417, 582, 612, 631`).
- OBSERVED: the only non-test place that sets `persist: true` is `server/src/workerd.ts:76` (grep `persist: *true` over server/src, cli/src, core/src). `core/test/bus-unpersisted.test.ts:10`: "Default Bus configuration: durable payloads are not persisted."
- So on a stock local server positions are assigned and the `log.synced` mark is real, but the log route has no past events to replay. INFERRED by the helper and not run: the route returns only the mark.
- OBSERVED `schema/src/event-log.ts:7-20`: the mark means "The reader now holds every event committed at or below this watermark".

New, verified:
- OBSERVED `core/src/session/runner/publish-llm-event.ts:106, 203-210`: the server batches streaming deltas for 100 ms before publishing. `client/src/solid/connection.ts:65-74`: the client batches received events for a further 10 ms.
- OBSERVED `publish-llm-event.ts:101-103`, OpenCode's own stated rule: "Never require a cross-source event order: each publishing fiber is sequential, so per-source order holds by construction, and consumers fold by id/ordinal rather than global position."
- OBSERVED `client/src/solid/connection.ts:127-132`: the client's only read of `durable.seq` is a debug log line.
- OBSERVED `server/src/handlers/message.ts:14-29`: a page cursor is `{id, order, direction}`, a message id. A page response carries no position saying which events it already includes.

From the helper, not yet opened by me (leads): `/api/event` frames carry no SSE id and the stream is "Volatile by contract"; permission and form asks and replies are ephemeral; the client orders by message-id string while the server orders by sequence; a page read during streaming returns an open text part as empty and the code calls its own guard a band-aid (`data.ts:784-797`); nothing orders events across sessions except arrival on the one stream.

## Q6 (added by the owner, about 18:20 ET): what Rex says about how OpenCode does it, and what alternatives exist

Source class: current web and docs, via Perplexity search and page fetch.
Queries, verbatim:
- Perplexity search: "Rex Superlogical terminal OpenCode sync how OpenCode does it"
- Perplexity search: "opencode v2 sync architecture durable events event log session replay client server"
- Perplexity search: "Durable Streams protocol resumable append-only stream offsets catch-up live tail AI token streaming"
- Perplexity search (last month): "Mitchell Hashimoto Rex OpenCode server client architecture remote agent sessions "opencode""
- Page fetches (highlights): OpenCode `specs/v2/session.md` (raw GitHub, dev branch); cotty RFC 0014 "State sync over a network"; cotty study "How Rex works"; Durable Streams `PROTOCOL.md`; kimaki.dev "OpenCode V2 migration guide"; Rex API reference; cotty experiments "Carriers of a session's state on a poor link" and "A remote shell on a poor link".

Null result: no statement by Rex or its builder about how OpenCode syncs sessions was found in either Rex query. What Rex says about OpenCode is integration only: the agent skill, a resume rule `opencode --session <id>`, and that OpenCode does not yet report what automatic restore needs. A community adapter reads OpenCode's SQLite file directly. Not searched: video transcripts, podcasts, Hacker News threads.

OpenCode's own contract, SOURCE (`specs/v2/session.md`, dev branch, official): "`sessions.log({ sessionID, after?, follow? })` ... reads public durable Session events after an exclusive aggregate sequence. With `follow: true`, it subscribes before replay and emits one synchronization marker at the captured watermark before live durable events continue. Live-only text, reasoning, tool-input, and compaction deltas are intentionally absent from replay. The instance-wide live event stream has different schemas and no replay guarantee." "Request/response consumers use authoritative Session projections such as messages, pending input, and context; replay consumers use the durable log."

What integrators of OpenCode report, SOURCE (kimaki.dev migration guide, third party, against 2.0.19): "SSE has no replay; deltas are lost on disconnect"; "`session.log` returns no history" with the workaround "record your own event log"; "Hydration reads are not atomic" with the workaround "hold live events while hydrating"; "Forms and permissions are in memory". "Restore state, not output. We tried replaying missed text from `message.list` with dedupe keys and dropped it".
- Agrees with my code reading (persist off by default).
- CONTRADICTION, unresolved: another third-party note (opencode-web compat doc, "researched against 2.0.29") says `GET /api/session/{id}/event?after=<seq>` replays durable events and a paged `/history?after=&limit=` exists. Our vendored checkout has the route as `/api/experimental/session/:id/log`. Versions differ; not checked which is current upstream.
- SOURCE (Cloudflare Agents docs, Vercel docs): hosted harnesses use the durable log: "Save the `event.durable.seq` cursor and pass it as `after` when reconnecting. The durable log does not replay uncommitted live text deltas." Cloudflare's `session.events()` gives "a snapshot of the session, then its live events".

Rex, SOURCE (Rex API reference, primary): "The connection starts receiving every event from the session ... before the server reads `view`. Apply `view` first, then each event whose `seq` is higher than the response's `seq`, even one that arrived before the response." "Events arrive in order, and their `seq` has no gaps. If the connection falls more than 8 MiB of events behind, the server closes it rather than skip events." A dropped client is kept "for up to 60 seconds".
- SOURCE (cotty study of Rex, third party, citing Rex docs): the terminal stream is a snapshot then every byte; "A client resumes it by sending the exact count of bytes it has used; a count one byte off is refused and the stream starts over." Not opened in Rex's own docs by me in this walk.

Durable Streams, SOURCE (PROTOCOL.md, primary, draft): "durable, append-only byte streams"; "Immutability by Position: Bytes at a given offset never change"; offsets are "opaque, lexicographically sortable"; `Stream-Up-To-Date: true` means "the client is caught up with all available data" and "does not indicate EOF"; `Stream-Closed: true` is EOF; "Kafka-style idempotent producers for exactly-once write semantics" using `(epoch, seq)`, where after a crash the producer "increments local epoch (0 → 1), resets seq to 0". Stated uses include "AI conversation histories and token streaming". In this design the token chunks themselves are appended to the stored stream.

State sync, SOURCE (cotty RFC 0014, third party design with its own measurements; QUIC, BBR, quinn-proto): "The kernel sends each view the newest state, as the rows that changed since the last version the client confirmed. A small update goes in one unreliable datagram. A larger one goes on a stream of its own, and a newer update never queues behind an older one." "If it is lost, the next update covers it." Inputs are numbered and each datagram "carries every input of the session that is not yet applied". Status-like events: "the newest is the one that counts ... no more than one in 100 ms".
- SOURCE (cotty experiments, 940 ms round trip, 2 Mbit/s, 0/2/10% loss; third party, five runs, not reproduced by me): at 10% loss a typed key showed after one round trip over UDP carriers and took 1.76 s median over TLS on TCP; quinn's Cubic window shrank "from 12,000 bytes down to 3 to 4 KB" and carried 25 frames of a flood against BBR's 71; mosh sent 10 to 13 kB a run where ssh sent 1.2 to 2.4 MB; "Sending only the newest state matters more than the transport."
- Consistent with our own measurements (Cubic's small window; datagram live text 176/208 ms against stream-only 341/825 ms on the phone-grade link).

Four families of design found, each with a primary source:
A. Facts and re-read (OpenCode): ordered durable facts, live-only deltas, re-read projections after a drop.
B. Everything in one stored log read by offset (Durable Streams): exact resume from an offset, an up-to-date mark, writer epoch and sequence for restarts.
C. State sync (mosh, cotty RFC 0014): always send the newest state as a difference from what the receiver confirmed; a loss is covered by the next update.
D. Query-driven sync (TanStack DB, Electric, Zero): the view's query is the demand; subsets load and are kept current.

## Q4 answered (about 18:45 ET), from the helper's parts 3 to 5 and anchors I opened

Opened by me: `client/src/solid/data.ts:1265-1281` (revert on the client), `core/src/session/projector.ts:1132-1150` (revert on the server), `data.ts:1782-1786` (client-made message id), `data.ts:784-797` (the "Band-aid" comment), `publish-llm-event.ts:101-103`. Fetched by the helper and not reopened by me: the Lamport 1978, Kulkarni 2014 (hybrid logical clocks), Naiad 2013 and Shared Arrangements 2020 quotes. From the saved mechanisms research, not reopened: how Electric, Zero, Replicache, PowerSync, Linear and LiveStore place positions.

Supported:
- One counter per session orders everything one writer commits, and that is all OpenCode uses: sequence assigned under a lock inside one transaction (OBSERVED by the helper, `bus.ts:320-326, 470`). OpenCode's stated rule is to never need an order across sources (OBSERVED by me, `publish-llm-event.ts:101-103`).
- A Lamport clock adds one thing: an order across several writers that respects every message between them (SOURCE, Lamport 1978, C1 and C2, helper-fetched). It cannot tell that two events were concurrent. A hybrid logical clock gives the same in 64 bits and stays near wall-clock time (SOURCE, Kulkarni 2014, helper-fetched). A frontier is about completeness, not order (SOURCE, Naiad 2013, helper-fetched).
- The places in our path where two sources meet, and how surveyed systems handle each without a Lamport clock:
  1. The user's own input, drawn before the writer records it. Systems number the client's inputs and have the server's stream say the last one applied (Replicache `lastMutationID`; Linear returns `lastSyncId` from a mutation; cotty RFC 0014 numbers inputs). MEMORY and SOURCE.
  2. A page or snapshot against events still arriving. Systems make the answer name the last position it includes (Rex API: apply events "whose `seq` is higher than the response's `seq`"; Electric `up-to-date`; Zero cookies). OpenCode does not, and guards with what its code calls a "Band-aid" (OBSERVED by me).
  3. The writer restarting. Systems add a writer identity or epoch beside the sequence (Durable Streams `(epoch, seq)`; Electric shape handle with `must-refetch`; LiveStore `backendId`). The Router today restarts the count and refuses the old position (MEMORY, saved Router report).
  4. Several sessions on one connection. No system surveyed orders across them; OpenCode's rule says not to.
- So for one writer per session, which the owner settled ("the router writes"), a Lamport or hybrid clock is not needed. It would be needed if a second machine could write to the same session's record, for example a gateway recording input while offline, or two Routers.

A hazard specific to our setup, INFERRED and untested:
- OBSERVED: on revert the server deletes by sequence (`projector.ts:1132-1150`) while the client deletes by comparing message-id strings (`data.ts:1270-1279`), and the client makes the id for the user's own prompt itself (`data.ts:1784`). Per the helper, ids are time-ordered from the minting process's clock (`schema/src/identifier.ts:8-31`, not opened by me).
- In stock OpenCode both sides run on one computer and one clock. In ours the client's ids come from the laptop's clock and the others from the machine's. If the two clocks differ, the client's string comparison on a revert could cut at the wrong place. Needs a test with a skewed clock before anything is claimed.

UNRESOLVED: version vectors from a primary source (the article failed to load twice for the helper); whether Lamport state must be persisted (the paper does not say); what the log route returns on a stock server when run (inferred from code only).

## Correction (about 19:00 ET), after the owner asked "in OpenCode isn't it meant for client server?"

I had written that in stock OpenCode the client and server run on one computer and one clock. That was wrong. OBSERVED by me:
- `cli/src/commands/handlers/default.ts:105`: "Managed and standalone servers run here; an explicit --server may be on another machine."
- `cli/src/commands/handlers/pair.ts:14-30`: `opencode pair` with `--remote` turns on a remote setting that restarts the service "with the tunnel".
- `client/src/solid/data.ts:1633-1650` (from the helper; comment text "Events can overtake this HTTP response on a remote connection").
So OpenCode is built as a client and a server that may be on different machines, and the revert-by-id hazard is OpenCode's own exposure in that use, not something our setup adds. Still untested.
What OpenCode's remote contract gives, by its own words: `/api/event` is "Volatile by contract: a slow consumer overflows and fails the stream, and events during disconnection are missed" (helper, `protocol/src/groups/event.ts:66-70`, not opened by me); recovery is re-reading projections.

## Correction to Q1 (18:28 ET, from the sync-engines family walk; anchor opened by me)

The 2025 TanStack blog quote in Q1, "The collection tracks which predicates it has already satisfied and only fetches the delta", is out of date for predicates. `packages/db/CHANGELOG.md:784` in the current repository removes the subset-algebra helpers (`isWhereSubset`, `isPredicateSubset`, `isLoadSubsetRequestSubsumedBy` and others). Per the helper's source reading (not opened by me): demands are now matched on exact keys; growth that requests only keys not yet covered and cursor continuation remain; there is no priority among demands and no fetch-ahead; "progressive" belongs to the Electric collection, not the core. The concept in Q1 stands (the view's query is the demand); the claim about automatic delta loading for overlapping predicates does not.
