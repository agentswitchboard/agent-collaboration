# Ledger: Overalls (overalls.dev), what to learn for the session path

Helper: research helper for the Lead, 4 December 2026. Frame: `FRAME.md` (twelve questions), shaped by the Lead's ten points.
Labels: OBSERVED (I read the line in source or on the page; quoted), SOURCE (a primary doc says so; quoted), INFERRED (mine), UNRESOLVED.
Status words: SHIPPED (code present and the ADR says implemented or names passing tests), PARTIAL (ADR "Implementation: partial"), PLANNED.
Source read: `github.com/ghuntley/overalls`, shallow clone of `trunk` at e329654822cb (26 Nov 2026), read under a scratch dir. Paths below are repo-relative.
Almost every ADR in this repo says "Implementation: partial". Read "SHIPPED" as "code and tests exist", not "proven in production on phones".

## 0. Who and what

- Built by Geoffrey Huntley (ghuntley), creator of the Ralph loop (an agent run in a loop until the work is done). SOURCE overalls.dev home: "Overalls is built by Geoffrey Huntley ... He created the Ralph loop". Earlier name: Loom. SOURCE ghuntley.com/bot: "my upcoming open-source project called Overalls (previously known as loom)".
- What it is: a self-hosted platform for persistent Firecracker dev machines plus a built-in agent. MIT. Research preview. SOURCE architecture page: "Marshall holds the record of what should exist. Lilly hosts make it physically true and report back."
- The parts that matter to us:
  - Marshall: the central control plane (Elixir, Phoenix, Ash, PostgreSQL). It owns agent threads, turns, the event log, the model loop and the browser terminal relay.
  - Lilly: the host agent. It dials out to Marshall.
  - terminald: the PTY multiplexer inside the guest, with rings.
  - Porsche: the SSH gateway. All of the Mila client's traffic goes through it.
  - Mila: native clients over a shared Rust core, one SSH connection per deployment.
  - Susan: a push relay that sees only ciphertext.
- 271 ADRs, each with a "review" document recording its evidence. AGENTS.md says Claude Code and Codex agents work in the repo at once. INFERRED: much of the code and prose is agent-written, and the evidence is self-reported reviews.

## 1. The saved record, who writes it, what a position means

- OBSERVED `marshall/lib/marshall/agents/event.ex`: table `agent_events`, `index [:thread_id, :sequence], unique: true`, `sequence` integer min 1, `kind` from a closed set (`:prompt, :turn_started, :assistant, :model_output, :tool_queued, :tool_result, ... :questions_requested, :questions_answered, ...`), `body` map.
- Writer: Marshall only. Each append takes `thread.next_event_sequence` and advances it in the same transaction under the thread row lock. OBSERVED `agents/model_calls.ex:625-640`. SOURCE ADR-0099: "Marshall owns agent roots, threads, turns, ordered events, model context ... Guest software remains a bounded executor." SHIPPED (PARTIAL overall).
- A position is a dense integer sequence per agent thread. A user thread spans machine "generations", and each generation is a separate agent thread with its own sequences. SOURCE ADR-0174: "Each admission, retry, archive and reopen keeps a durable generation row"; reads take `?generation=N`.
- Positions people see skip the model's raw output. OBSERVED `threads/read_markers.ex:1-5`: "Positions count durable agent events other than streamed model output, the same events the transcript shows."
- Context is kept apart from the transcript. SOURCE ADR-0178: "`Marshall.Agents` owns immutable context snapshots and checkpoints separately from retained transcript events." Compaction is its own durable work.
- The notification feed has its own dense sequence under an advisory lock. SOURCE ADR-0261: "Feed sequences stay dense under duplicate and crashed job runs."
- Terminal output is a different record and is never in the database. SOURCE ADR-0083: "Terminal bytes never touch the database." Each guest session keeps a raw byte ring with absolute cursors (ADR-0082: "default 1 MiB, growing to 8 MiB within a 64 MiB VM-wide budget"). SHIPPED (PARTIAL).

## 2. Opening and catching up

- Browser: the newest 100 events, newest first and then reversed, re-polled every 2 s. OBSERVED `marshall/lib/marshall/threads.ex:106-118` (`sort(sequence: :desc) |> limit(limit)`) and `marshall_web/live/threads_live.ex:106,133-135` (`Process.send_after(self(), :refresh_threads, 2_000)`). SHIPPED.
- Native client and CLI: replay forward from a position. OBSERVED `marshall/ssh/commands.ex:488-506`: `thread turns <id> --after N` returns up to 100 events oldest first, cut to a byte budget, with `next_after`. `events_after` is documented "strictly after the given sequence in ascending order, and exclude streamed model output" (`threads.ex:124-128`). SHIPPED.
- After a reconnect: re-read everything. SOURCE ADR-0142: "A connect always triggers a full read of durable state, and pushes are hints only." Mila's watch says callers "refresh after reconnect" (OBSERVED `mila/rust/mila-session/src/watch.rs:6-7`).
- Terminal attach: the client sends a cursor, or none for "the whole replay buffer". OBSERVED `mila/rust/mila-runtime/src/terminal.rs` `resume_cursor`: "None asks for the server's whole replay buffer on the first attach." The server header says where it actually starts (`from`). If the client knew a cursor and `from != cursor`, the client counts a "jump" and forces a screen reset (`header()`: "a changed known cursor MUST request a screen reset"). SHIPPED in the reducer; device acceptance open (ADR-0249).
- What decides between replay and a fresh window: for the terminal, the server's retained ring. INFERRED for threads: the kind of view decides (browser takes the newest window, client replays after N). No rule is written down.

## 3. Live output, loss, slow readers

- Agent text is not streamed to viewers at all. OBSERVED `ziggy/lib/ziggy/agent_stream.ex`: "Only completed output items and the final response may cross to Marshall. Partial deltas, contradictory terminal frames and oversized responses MUST fail without tool dispatch." The upstream model call does stream (`"stream" => true`, `agents/model_protocol.ex:271`). Ziggy collects the stream and forwards only finished items. The UI labels a model output "Response received" (`threads_live.ex:3267`). SHIPPED, and deliberate.
- Terminal bytes travel over one persistent WebSocket per host with multiplexed channels. SOURCE ADR-0083: "Frames carry a 15-byte header (channel, type, sequence) with bounded payloads." The stream "reconnects with bounded backoff; channels and guest managers are rebuilt on reconnect while guest sessions survive and replay."
- Slow reader at the source: the source pauses and drops nothing. SOURCE ADR-0082: "Backpressure pauses the PTY pump behind a viewer high-water mark instead of dropping bytes."
- Slow reader at the relay: that one viewer is cut off. SOURCE ADR-0083: "Marshall closes an individual viewer channel when that viewer's mailbox reaches its fixed high-water mark without blocking other viewers."
- Credit flow at the SSH gateway. SOURCE ADR-0223: it "acknowledges output only after the local SSH send succeeds"; "Output credit is granted only after a successful local send (planned Covenant obligation)."
- Bulk and control are kept on separate connections. SOURCE ADR-0223, alternatives: "Relaying over the control websocket. Rejected: terminal bandwidth would share the control link's backpressure."

## 4. What goes first

- I found no priority or demand scheduler for history or live data. UNRESOLVED/absent. Queries: grep for `priority`, `demand`, `visible`, `viewport` in marshall, porsche and mila returned nothing relevant.
- The viewer names what it watches. SOURCE ADR-0222: "`watch [--machine M]… [--thread T]… [--session]`, JSON lines with a 15-second heartbeat, fed by control-plane hints." The edge collapses repeats. OBSERVED `porsche/lib/porsche/ssh/watch.ex:1-11`: it "coalesces hints for a short debounce window and writes one change notice per identifier. Notices carry only identifiers: clients re-read through the ordinary authorized commands." Pending hints are a `MapSet` (`queue/3`), so N changes become one notice.
- Limits per service, not per item. SOURCE ADR-0142: per-service largest frame and `in_flight` (defaults 1 MiB, 1 MiB, 8).
- INFERRED: they avoid the priority problem because nothing large or continuous rides the control link, and agent text is never streamed.

## 5. Many devices, many machines, the central piece

- Central carries everything; the opposite of our layout. The host dials out (SOURCE architecture page: "Each host's Lilly dials out to Marshall with its own revocable credential"). The browser terminal is relayed: "The browser terminal is relayed through Marshall, over the connection the host dialled out, so it pays the round trip to the control-plane region." SSH, web apps and the editor go direct to the host region through Audi.
- Many viewers of one terminal: each viewer gets its own channel and guest attachment; the guest fans out (ADR-0083). Caps: "eight viewers per session and 128 per daemon" (ADR-0082). One writer (ADR-0083 review: "creator-only writable attachments").
- Who can read what: checked when each action runs. SOURCE architecture page: "Cedar policies are evaluated when each action runs, not when a page was loaded." The watch heartbeat "repeats the subscription, so revoked authority ends the stream within one interval" (porsche watch moduledoc). A terminal viewer rechecks on hints, with a 1 s poll backstop (ADR-0141); a gateway attach is rechecked every 5 s (ADR-0223).
- Read position is per person and kept on the server. SOURCE ADR-0222: "Unread state is a server-side `Marshall.Threads.ReadMarker`: monotonic"; rejected alternative: "Client-side unread state. Rejected: it diverges across devices and the browser."
- Push relay that cannot read. SOURCE ADR-0224: "Pokes are content-free to Susan: the payload is end-to-end encrypted to the device's X25519 key; Susan sees only ciphertext, push key and collapse id." "Retries never double-notify: a sent delivery id answers 204." Its outage "only delays notifications; Mila's `watch` stream still works while the app is open." SHIPPED in machine tests; real APNs/FCM delivery open (ADR-0220/0249 gaps).
- Device to deployment: one SSH connection per deployment carries every command, watch and terminal attach as exec channels (ADR-0220: "All deployment interaction goes through one SSH connection to Porsche per deployment"). Each deployment gets its own P-256 hardware device key "so deployments cannot correlate a device".

## 6. The person's own actions: once only, and surviving a drop

- Client-minted id, submit once, then poll. SOURCE ADR-0220: "Mutations use client-allocated `porsche-<32 hex>` request ids with `--no-wait`, then poll `request show`; a request is never resubmitted."
- OBSERVED `mila/rust/mila-runtime/src/mutation.rs`: phases `Submitted, Uncertain, Accepted, Succeeded, Failed, Refused`. "uncertainty transitions to polling and MUST never create a second submission id"; terminal phases absorb late replies. SHIPPED (Hegel state-machine tests named in ADR-0220).
- Dropped connection: no hidden redelivery. SOURCE ADR-0142: "A request whose connection drops resolves as `:unproven` and is never replayed (no hidden redelivery)."
- An answer is bound to its question. ADR-0249: "thread answers name the question reported by an authenticated `thread show`"; the CLI form is `thread answer <thread> <question> -`.
- Terminal input: the per-channel sequence only goes up. SOURCE ADR-0083: "Marshall numbers input sequences per channel and Lilly applies only strictly increasing sequences, so a replayed frame can never execute twice."
- The older, replaced design wrote each input attempt to a journal before sending it. SOURCE ADR-0020: "Journal the attempt before sending any bytes. Duplicate retries return `already_attempted` ... Input is an at-most-once attempt, not an exactly-once guest command execution."
- Model work: "Claimed work never returns to queued. A safe overload retry MUST use a fresh ModelCall ID" (OBSERVED `agents/model_calls.ex:21-25`). ADR-0280 explains why: a re-queued call "reused the consumed request ID and failed". Retry is allowed only when the provider proves an overload "before output".

## 7. What the device keeps, and keeping it honest after a crash

- Only an offline machine list. OBSERVED `mila/rust/mila-runtime/src/snapshot.rs`:
  - an "Owner-only persistence boundary";
  - `save_snapshot_if_newer`: "a stale native response cannot overwrite newer offline data and invalid data is rejected before a write occurs";
  - `#[serde(deny_unknown_fields)]`, a `version`, and `saved_at` compared on write;
  - decode refuses cross-deployment bytes.
- ADR-0249: "atomic failure preservation and complete-only offline projections". I read this as: only a complete listing is cached, and a failed refresh keeps the old one.
- I found no transcript cache on the device (INFERRED from the module list; `mila-runtime/src` has `snapshot.rs` for machines only).
- Terminal state on the device is counters only. OBSERVED `terminal.rs`: "Terminal state MUST retain only counters and closed values, never output bytes."

## 8. What they got wrong, changed, or measured

1. They threw away central relay of live bytes.
   - ADR-0019/0020/0021 relayed terminal bytes through Marshall: 100 ms polls, encrypted PostgreSQL mailboxes (64 KiB of output, one 4 KiB pending input), fences and journals.
   - ADR-0083 replaced it: "That design cannot carry many terminals with full escape-sequence fidelity, its latency floor is the poll interval, and its complexity exists mostly to make polled delivery safe. Terminal sessions are now durable inside the guest (ADR-0082), so the control plane no longer needs to own terminal bytes at all."
2. Polling plus time windows failed under load. SOURCE ADR-0140:
   - "Under load these windows fail closed for healthy work. After a real loss they fail open for the length of the window."
   - Measured: "observation gaps reached 4.3 s".
   - The new rules: "Slowness is never evidence of loss", "A restart means unproven", "Backstop expiries are long and exist only to catch lost events."
   - A kernel watcher reports SIGKILL "within 50 ms (8.1 ms measured)" (NixOS test).
3. Transport fallback trap. SOURCE ADR-0141: "one ping slower than the 2.5-second fallback threshold left loaded browsers on a transport that never joined". Long-poll was removed; WebSocket only.
4. Everything polled every second. ADR-0142 moved it all to one WebSocket per service ("Marshall cannot push anything, so revocation ... and new work wait for the next poll").
5. Scheduling correction. ADR-0140: "'No lost ticks' applies to explicit requests, not periodic ticks". Back-to-back samples starved a relaunch "for minutes".
6. Retry identity. ADR-0280: re-queuing a model call reused its consumed id. Fix: a fresh id per attempt, retry only on provable pre-output overload.
7. Numbers:
   - Audi readiness diagnostic: 10,000 routes in about 4.7 s per round (sandboxed DB; excludes TLS and transport; `docs/architecture/measurements/2026-09-18-audi-readiness.json`).
   - Nothing on terminal or thread latency, phone links or reconnect time. SOURCE ADR-0141: "No native measurement of push latency has been recorded yet."

## 9. New to us (the most valuable part)

Mapped to the open choices: (a) what a returning device gets; (b) how live text travels; (c) whether live text is saved; (d) save before show; (e) one phone link shared by two machines; (f) how history loads.

1. Hints, not data, on the live channel; the reader pulls from its own position.
   - Their live channel carries only coalesced "{kind, id} changed" notices. The client re-reads with `thread turns --after N`. Lost hints cost nothing: a reconnect or resync always re-reads, and a heartbeat backs it up.
   - Why it matters (a, e): a dirty flag is tiny, idempotent and collapsible ("newest wins" for free), so it suits a terrible link and a shared phone link. The ordering problem moves into one pull from a known position.
   - Cost: one extra round trip per change, which hurts on a high-latency phone. They can pay it because they do not stream text.
   - INFERRED hybrid worth testing: stream live text as now, but make catch-up after any doubt a pull from position, with the hint as the trigger.
2. Final-only agent output, as a stated rule.
   - Partial deltas never cross into the record, and model output is not even counted in positions.
   - Why it matters (b, c, d): one clean answer to "is live text saved?" is "no, never; only finished items get a position". Live text then sits beside the record and outside it.
   - They take this to the extreme of not showing live text at all, which fails our "feels like a local tool" test. The split itself still carries over: ephemeral text with no position, durable items with positions.
3. "Uncertain" as a visible state.
   - The client keeps one id for the life of an action, polls by that id, and never resubmits; a dropped request is `:unproven`.
   - Why it matters for interrupt and approve over a drop: the shim can hold "uncertain" and ask the Router by id, instead of re-sending.
   - It also fits the client-probe finding that the unchanged client blocks on a held reply: a timeout should resolve to "uncertain, asking", not to a resend.
4. The client detects the jump; the server decides it.
   - The client remembers its cursor. The server answers with where it will actually start. A mismatch means "you missed some; reset the view".
   - Why it matters (a): a precise, testable contract for "changes you missed vs a fresh window". The server picks by what it still holds, the client finds out by comparing, and no extra negotiation is needed.
5. Every restart is unproven and gets a new incarnation; numbers are never reused.
   - Attach generations are never reused ("Never reuse a channel generation, even at the integer boundary"), the ring has a fresh incarnation, and "A restarted view is empty".
   - Why it matters for our position question: when the Router or the shim restarts, a position needs an incarnation beside its sequence.
6. Two slow-reader rules at two layers.
   - The source pauses and drops nothing; the relay drops the one slow viewer and keeps the others going.
   - Why it matters (e): with two machines on one phone link, each machine's sender can pause its own stream, while the shared link drops or reopens only the stalled stream.
7. Keep bulk off the control path.
   - They rejected sharing the terminal with the control link because of backpressure.
   - For us: approvals and other central messages are already on a separate connection, which is consistent. Inside one QUIC connection, separate streams give the same separation only if flow-control credit is also separate (INFERRED).
8. Read position per person, kept by the record's owner. "Unread" is a monotonic marker on the server, shared by every device. New to us: where "where I read to" lives for many devices. Ours could live with the Router, per person.
9. A content-free poke through the central piece.
   - The central relay forwards only ciphertext plus a collapse id. The device then fetches from the owner.
   - Why it matters for central carrying approvals: central can announce "machine X has something for you" without holding the approval text. The device then asks the machine directly.

## 10. Where their situation differs

- Central owns the record, the agent loop and the terminal relay. Ours is the reverse: the machine's Router owns the record and central only introduces. Lessons about central authority (Cedar at execution time, multiple Marshall nodes on one PostgreSQL) do not carry over. The lesson that they moved bytes out of central does.
- No streamed live text, so their hardest problem is far smaller than ours, and their "live" yardstick is a 2 s browser poll.
- TCP everywhere (WebSocket, SSH). No QUIC, no datagrams, no lossy-link design, and no phone-link measurements found. The nearest match to our one connection per machine is Mila's one SSH connection per deployment, multiplexing exec channels.
- They own their clients (LiveView, Mila), so they can change the client to fit the protocol. We feed an unchanged OpenCode client through a shim.
- Many Marshall nodes share PostgreSQL. We have one writer on SQLite per machine.
- Maturity: most relevant ADRs say "partial"; Mila device acceptance (real iOS, APNs and FCM) is open. Treat the evidence as design intent plus component tests.

## Queries run (verbatim)

- Tavily search: `Geoffrey Huntley overalls.dev AI-first developer platform`
- WebSearch: `ghuntley.com overalls`
- Tavily extract: `https://ghuntley.com/bot/`, `https://prehistoriq.com/stacks/ghuntley/` (query `Overalls Loom architecture agent threads sessions control plane`)
- WebFetch `https://overalls.dev/architecture.html`: returned a summary only, so I re-read it with curl and stripped the HTML.
- Local greps in the clone: `after_sequence|since_sequence|cursor|delta`, `model_output`, `stream`, `watch`, `snapshot`, `priority|demand|visible|viewport` (the last found nothing relevant).
- DeepWiki: not used. The clone was faster and primary.

## Pages opened

- overalls.dev/architecture.html (full; curl and strip)
- overalls.dev home (snippet through search)
- ghuntley.com/bot
- prehistoriq.com/stacks/ghuntley
- github.com/ghuntley/overalls (cloned)

ADRs read in full or in their decision sections: 0019, 0020, 0021, 0082, 0083, 0099, 0100, 0140, 0141, 0142, 0174, 0178, 0220, 0222, 0223, 0224, 0249, 0252, 0255, 0261, 0280.
Review read: 2026-09-18-fleet-mosh (Mosh is enabled for host admin access only, not for users or clients).

Failed: none. WebFetch would not give verbatim text, so I used curl.

## Not established

- How the Mila native thread screen actually stays current (does it pull after a watch notice, and from what position?). The Linux GTK pages exist; I did not trace them.
- Any reconnect-time, latency or bandwidth number on a bad link.
- Whether ADR-0099's "prompt idempotency" uses a client id for prompts typed in the browser (I saw the id only for Mila and CLI mutations).
- The guest ring's behaviour when a viewer's cursor is older than the ring, beyond "reports any truncated prefix explicitly". I did not read `terminald/src/ring.rs`.
- The author's own long-form writing on this architecture. I found none beyond the site and the ADRs.

---

# Follow-up (Lead request, 4 Dec 2026): hint then pull in the chat view; the ring; questions to a device; client/server moves

Same clone (trunk e329654). Same labels.

## F1. "Hint, then pull from position" in the native thread view: it does not exist end to end

Short answer, OBSERVED across all four native clients: a watch notice makes the client re-read *lists and controls* from scratch. No native client keeps a transcript position or calls `thread turns --after N` in response to a notice. The native thread screen is a control surface (title, busy, pending question, latest plan), not a chat transcript. The pull-from-position path exists end to end only for *agents* subscribed to threads (F1.5).

### F1.1 From notice to read, per client

- **Watch notice (server side).** Porsche coalesces `{kind, id}` hints into a set and writes one notice per id. Notices carry only identifiers (`porsche/lib/porsche/ssh/watch.ex:1-11`, `queue/3`, `drain/1`).
- **Apple.**
  - `MilaWatch.swift` turns every `machine | thread | terminal_session | session | resync | watching` notice into one `.hint` with no id kept. Its doc comment: "Watch notices are invalidation hints only ... a hint performs ordinary authenticated reads".
  - The hint calls `refreshForWatch()` (`MilaNativeUI.swift:70-78`): `machines.refresh()`, then `threads.list()`, then `threads.show(detail)` if a thread is open.
  - `show` reads `thread show` only. `MilaThreadDetail` holds "the open question and latest plan identities needed to answer or decide, never their content" (`MilaThreads.swift`).
  - The Apple UI never calls `thread turns` (grep for "turns" in `MilaNativeUI.swift` found nothing).
- **Linux GTK.**
  - The worker maps any notice to `WatchHint::Refresh`. `poll()` collapses up to 16 queued hints into one (`session/watch.rs:80-95, 255-275`).
  - Refresh runs every registered `rerender` callback (`main.rs:372-377`). The registered pages are deployments, SSH keys and the machine list (`main.rs:883,886`; `pages.rs:430`).
  - The Threads page never registers. OBSERVED: a thread notice does not refresh the open thread on Linux.
  - When the person opens or refreshes a thread, `load` clears the event list and then calls `thread show` and `thread turns` *without* `--after`, so the server returns events from sequence 1, up to 100. Each event renders as a label of its *kind* only (`pages.rs:1068-1124`).
- **Android.**
  - A hint runs `refreshListing()`: the machine list, which it also saves as the offline snapshot, plus `threadListing()` (`MilaNativeUi.kt:211-238`).
  - "Turns" is a button the person presses, sent with no `after` argument (`MilaNativeUi.kt:805-840`).
- **Windows.** "Turns" is a manual action (`MainWindow.xaml.cs:1121`, `ThreadListing.cs:103`).
- Why no client follows a position (INFERRED): native clients do not render conversation content, so there is nothing to append to. Conversation reading lives in the browser LiveView, which re-reads the newest 100 every 2 s (main ledger §2).

### F1.2 What the screen does while it waits

- Apple `list()` sets `.loading` and keeps the old rows until success. On failure the state is `.failed` and the rows are not cleared. `show()` failure sets `detail = nil`. Each result is fenced by a token, so a late reply after a rebind is dropped ("fences late results").
- Linux `load` clears the events first, then reads synchronously. The person sees an empty list until the read returns. INFERRED: the read appears to run on the GTK main thread, so the window may stall on a slow link; I did not trace `with_live` threading.
- Android keeps the previous `threadListing` unless the new read succeeds.

### F1.3 On reconnect

- Apple `phaseChanged` → `threads.bind(adapter)`, which clears rows and detail. Then `watch.bind(adapter)` and a machine refresh. The screen goes empty and refills from full reads.
- The watch reconnect itself re-subscribes and does nothing else ("reconnect replaces only the subscription"). Waits: 1 s, then 3 s retries.
- Linux: on `Established`, every rerender callback runs. `AuthorityLost` or `TransportLost` → `session_lost()`.
- Android: on authority loss it signs out, drops the thread listing and returns to Machines. While signed out it shows the offline machine snapshot with a "MachinesOffline" status.
- Server-side rule behind all of this. SOURCE ADR-0142: "A connect always triggers a full read of durable state, and pushes are hints only."

### F1.4 When the position is no longer served

- Thread events are retained until explicit user deletion, including after the VM is deleted (ADR-0099, ADR-0174). For events, "no longer served" happens only through a generation change.
  - A reopened thread gets a new agent thread with new sequences.
  - Reads take a generation, and "an unknown generation is refused" (ADR-0174).
  - Native clients hold no sequence, so they never meet this case.
- Read markers clamp: `mark!(actor.id, thread, min(position, last))` (`threads/read_markers.ex`), so a position past the end cannot be stored.

### F1.5 Where pull-from-position does run end to end: agent subscribers

- `ThreadDelivery.deliver_one` (`agents/thread_delivery.ex:115-145`):
  - It finds an active receiver with `EXISTS (... e.sequence > r.cursor)`, reads exactly one notification `sequence > receiver.cursor`, and admits a notification turn under the request key `"subscription:" <> receiver.id <> ":" <> sequence`.
  - Then: `acknowledge` with `cursor: event.sequence`, in the same transaction.
  - Failure → `defer` 5 s.
  - Comment: "commit one notification turn with its cursor acknowledgement".
- The cursor lives on the server per receiver. The idempotency key is (receiver, sequence), so a crashed run re-delivers to the same key.
- The feed being followed is a separate, content-free log keyed by the *user* thread, not the per-generation content log. `ThreadFeed`: "serialize on the user thread's advisory lock and take the next dense sequence, so replay cursors never skip or reuse a position. Metadata MUST stay content-free." SOURCE ADR-0252: "old generation cursors cannot hide new events."
- NEW TO US (two logs): a small content-free *notice* log with stable positions across identity changes ("turn finished", "machine purged"), beside the content log. A follower holds its position in the notice log and reads content through ordinary reads.

## F2. terminald ring when a cursor is older than the ring

- OBSERVED `nix/domains/artifacts/terminald/src/ring.rs`.
  - The ring is a `VecDeque<u8>` with `base`, the absolute cursor of its oldest byte.
  - `push` drops the oldest bytes and advances `base` by exactly the dropped count ("ring-append-truncates-oldest-only").
  - `replay_from(cursor)`: `start = cursor.max(self.base)`; if `start >= tail` it returns `(tail, [])`, otherwise `(start, suffix)`. Doc: "when older bytes were truncated it MUST report the actual start so callers can expose the skipped range explicitly."
- Cases:
  - **Cursor older than the ring:** it starts at `base`, and the reply's start ≠ the requested cursor.
  - **Cursor beyond the tail** (for example a cursor from a previous ring): it is clamped to `tail` with no bytes.
  - Tests: `replay_from(9)` on a ring whose tail is 5 returns `(5, [])` (ring.rs:157-160).
- Attach replies `OP_OK` with `replay_start` (u64) and `replay_length` (u32), then the replay bytes (`session.rs:633-670`). Max 8 viewers.
- The client side: if `from != cursor`, count a jump and require a screen reset (Mila reducer, main ledger §2). The server never refuses an old cursor; it serves what it has and says where that starts.
- A daemon restart ends sessions, and session ids are random, so an old id fails to attach (ADR-0082: "Session IDs now use independent random entropy instead of restarting a counter").
- Backpressure: one stalled viewer pauses the PTY for *every* viewer of that session. OBSERVED `session.rs:895-899`: "while any current viewer queue is above the high watermark it MUST pause reading instead of dropping bytes", and "Waiting for one session's viewer credit MUST NOT retain the daemon's shared drain mutex" (other sessions keep flowing).
  - INFERRED: Marshall's per-viewer high-water close (ADR-0083) is what stops one slow phone from freezing the program's output for a desktop viewer. That holds only for viewers relayed through Marshall.

## F3. How a question or approval reaches a device and gets answered

There are no per-tool permission approvals in Overalls. The human gates are: (a) planning questions from the `request_user_input` tool, and (b) plan proposals to approve or revise. Steps, OBSERVED unless marked:

1. **The agent asks.** `Planning.request_questions_locked!` runs under the turn and thread locks.
   - It requires an active running root Plan turn.
   - It appends `:questions_requested` to the event log and writes an audit row.
   - It calls `Notifications.Producer.needs_input!(thread)` (`agents/planning.ex:141-185`).
   - Comment: "no second pending barrier may overtake the first."
   - A plan proposal calls the same producer (`planning.ex:425`).
2. **The producer runs after commit.**
   - It registers a `Ledger.after_commit` callback. After the outer commit, one new transaction creates a `Delivery` per device plus its Oban job.
   - Recipients: "the thread's current writers other than the acting user"; devices must be active and enabled (`notifications/producer.ex:1-12`).
   - Collapse key `"needs_input:" <> thread_id`. "A device MUST hold at most one open delivery per collapse key; a newer fact for the same key is recorded as dropped(coalesced)" (`producer.ex:80,112-122`).
3. **Delivery.** `DeliveryWorker` (Oban, 8 attempts, jittered backoff, honours `Retry-After`).
   - 404/410 invalidates the device. "pokes older than about an hour drop".
   - The delivery id is Susan's idempotency key (SOURCE ADR-0225).
4. **What the poke carries.** `protocol/lib/overalls_protocol/push_poke.ex`.
   - Plaintext `{"kind":"needs_input","route":ROUTE,"v":1}`, at most 512 bytes. The kinds are a closed set with one member: `needs_input`.
   - Sealed to the device's X25519 key (ephemeral X25519 → HKDF-SHA256 → ChaCha20-Poly1305). The AAD binds the deployment host.
   - "Sealing MUST refuse any other plaintext, so prompts, output, names and credentials cannot be sent."
   - Marshall signs the outer body with its Ed25519 install identity.
   - Susan sees: the push key, deployment, ciphertext, kind, collapse id, delivery id, nonce and issue time (ADR-0224, body ≤ 1 KiB). APNs/FCM/WNS see only ciphertext, the collapse id and a fixed localization key for the title.
5. **The device opens it.**
   - Mila decrypts the route and navigates. The app must hold an authenticated session over its SSH connection to read anything.
   - It reads `thread show`, which returns `pending_question: {id, questions, inserted_at}` and `latest_plan: {id, text, digest, event_sequence, ...}` (`ssh/commands.ex:540-555`).
   - So the *question text travels only over the authenticated session*, never through the relay.
6. **The person answers.**
   - `thread answer <thread> <question> -`, with the answers JSON on stdin (≤ 64 KiB) and a client request id (`porsche-<hex>`).
   - Porsche → Marshall `mutate`: the receipt and the domain mutation commit in one transaction; a same-user retry with the same id compares semantic inputs and returns the pinned receipt; different inputs → `idempotency_conflict` (`ssh/commands.ex:160-204`).
   - Domain rule (`planning.ex:225-290`):
     - "The first complete answer set wins atomically. Same-key retries replay only the same actor and answers; competing answers MUST NOT replace the winner."
     - Outcomes: `answered` (or a replay of the same answer), `already_answered`, `stale_question` (the turn is no longer running or active), and access-revoked → the question is cancelled and reported as `stale_question`.
   - On success it appends `:questions_answered` plus a `:tool_result` carrying the answers, so the agent loop continues from the log.
7. **Plan approval.** `thread plan approve <thread> <plan>` binds the plan id. It is refused with `stale_proposal` unless the id is the latest proposal, with `already_implemented` if another approval won, and with `thread_busy` if a turn is active. A same-key retry returns the original turn (`planning.ex:440-500`).
8. **Two devices answer at once.** The first commit wins; the second gets `already_answered`. Every notified device converges on the next `thread show` or hint. Mila's mutation tracker treats a lost reply as `Uncertain` and polls `request show` by the same id.

Transferable shape (INFERRED): central relays a sealed "go look at thread X" with a collapse key. The device fetches the question from the owner over its own authenticated path. The answer names the exact question id. The owner decides first-wins and reports "stale" or "already answered" as normal outcomes.

## F4. Ordering or dedup moved between client and server

1. **Terminal output ordering and dedup moved from the central relay to the source ring plus a client-held cursor.**
   - Before (ADR-0021): "Absolute byte offsets deduplicate replayed pages; Lilly advances its cursor only after Marshall acknowledges it". Each viewer started "at the current mailbox tail", and the mailbox kept 64 KiB in encrypted PostgreSQL.
   - After (ADR-0082/0083): the guest ring is the only output store. The viewer (browser, or Mila's reducer) holds the cursor and asks to resume from it; the server answers with the real start. Marshall holds "terminal state only in memory".
   - Reason (ADR-0083): "its latency floor is the poll interval, and its complexity exists mostly to make polled delivery safe ... the control plane no longer needs to own terminal bytes at all".
   - The direction, in our terms: the position moved *to the reader*, and the record moved *to the source*.
2. **Terminal input dedup moved from a durable per-attempt journal at the host to an in-stream sequence check.**
   - Before (ADR-0020): "Journal the attempt before sending any bytes ... a crash between journal publication and socket send can lose input", plus an explicit "uncertain" result and a forced writer release.
   - After (ADR-0083): "Marshall numbers input sequences per channel and Lilly applies only strictly increasing sequences".
   - Numbering stays on the server (Marshall), not the client.
   - INFERRED: they accepted weaker restart semantics, because the sessions now live in the guest and survive host-side stream restarts.
3. **Unread position: kept on the server on purpose.** It was not moved, but client-side was the named rejected alternative: "Client-side unread state. Rejected: it diverges across devices and the browser." The marker is monotonic and clamped to the last sequence (ADR-0222).
4. **Mutation dedup logic moved out of the UI layer into a shared core.** Flutter/Dart → Rust `mila-runtime` (ADR-0249): "Duplicate domain logic in each native client. Rejected: divergence would undermine protocol and authorization invariants."
   - This is client to shared client core, not client to server. The server's pinned receipts were always the real dedup.
   - Apple still also keeps `usedRequestIDs` and refuses reuse before the bridge (`MilaThreads.swift` `perform`).
5. **Subscription revocation moved from lazy (at delivery) to eager (a job in the authority-changing transaction).** Reason (ADR-0261): "a subscription whose owner had lost access stayed `active` indefinitely". This is server internal, recorded for completeness.
6. **The reverse direction (server to client): none found.** Grep for "client-side", "on the client" and "server-side" across the ADRs gave only items 3 and 4.

## Follow-up queries and greps (all local)

`thread turns|next_after` in mila; `onHint|refreshForWatch|turns` in the Apple sources; `rerender` in the Linux sources; `watch` in Android `MilaNativeUi.kt`; `replay_from|high.water|pause` in terminald; `needs_input|collapse` in Marshall notifications; `answer|stale|already` in planning.ex; `client-side|server-side` across the ADRs.

Read: PARITY_MATRIX.md, ADR-0225, ring.rs (all), terminald session.rs (attach and pump sections), thread_delivery.ex, thread_feed.ex, thread_tool.ex replay, planning.ex (question, answer and plan sections), push_poke.ex, producer.ex, ssh/commands.ex (mutate, thread answer, views).

Not established:
- Whether the Linux `with_live` read blocks the GTK main thread.
- The exact Mila handler that opens a poke route (I read the poke format and the Rust push module headers, not the iOS notification extension).
- Whether the browser LiveView subscribes to any hint for threads (it polls every 2 s; I saw no thread hint subscription in `threads_live.ex`).
