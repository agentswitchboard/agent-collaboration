# Level 1 research, night of 27 November 2026

Three of four read-only research agents (Opus) reported; the Lead condensed their reports here and marks what the Lead opened itself. Main is `d17154cc7` (then `80a012e8d` after the two link tests). The fourth report (central operation by operation against the owner's designs) had not arrived when this was written.

## 1. The started Router tools work (branch `feat/router-tools-central`) against main

**Bottom line: the branch cannot be reused as code; main already has the transport.**

- The 15 approved tools and their central operations (owner record line 360; approved spec `~/dev/memory-logs/projects/2026/2026-11-codex-router/owner-pages/2026-11-15-cli-mcp-lane/f4-tool-surface/specification.html`, rule R1; **Lead read the spec's R1 table and input table**):

| Tool | Central operation | Path |
| --- | --- | --- |
| message_send | Mail: SendMessage | outbox |
| message_reply | Mail: SendMessage (reply link kept on the Mac message) | outbox |
| thread_post | Workspace: ThreadPost | outbox |
| thread_resolve | Workspace: ResolveThread | immediate |
| thread_leave | Workspace: LeaveThread | immediate |
| inbox_acknowledge | Workspace: MarkRead | immediate |
| inbox_fetch | Workspace: Inbox | immediate |
| project_show, thread_show, post_show | Workspace: Show | immediate |
| project_list, thread_list, post_list, post_search, work_trail_show | Workspace: List | immediate |

- Branch: merge-base `62833154e`; PR 4 work is `9148f86d9`, `aaa3a7a9d` and about 25 test commits through `cef67159b` (109 files, +9,752). Its verifier's report (`tmp/f4/verifier/report.md` in that worktree): compiled and passed a signed selection at `cef67159`; never ran the live and Turmoil observations; the rebind onto newer link code stopped at CreateArea; halted "for owner replanning".
- Main since then: every file PR 4 created is deleted; its seam (`LinkCalls`, `RouterLinkCalls`) no longer exists; `interaction-storage` is gone; `switchboard-central-link` and `switchboard-message-custody` are new. Removals: #301, #312, #313, #314, #429. Replacement: #382, #388, #408.
- **How "send a message" reaches central on main** (agent's trace; **Lead read steps 7 and 8**):
  1. `collaboration-mcp/src/mcp_server/message_tools.rs:40` `message_send`
  2. `collaboration-service/src/collaboration_application/message_operations.rs:111,120` (`admit_caller`, `send`)
  3. port trait `collaboration-protocol/src/message_tools.rs:138` `MessageUnitPort`
  4. port implementation `switchboard-message-system/src/message_tool_port.rs:63-103` (`MessageFront`): `reserve()`, `submit(Caller::Session, SubmissionPayload::SendMessage)`, `resolve()`
  5. wiring `codex-router-host/src/collaboration_runtime/startup_composition.rs` about 505-514
  6. `switchboard-message-custody/src/custody_admission.rs:190,343`
  7. `custody_submission.rs:112` `choose_submission_route`: SendMessage and Workspace ThreadPost go to the outbox; **every other Workspace operation and every Mail operation other than SendMessage go immediate**
  8. `outbox_wire.rs:13` `request_for_write` builds `RequestPayload::Mail` or `RequestPayload::Workspace`
  9. `central-link-client/src/ready_lane.rs`, `switchboard-central-link/src/link_lane.rs:288,395`, the link driver, the socket; central serves in `collaboration-central-tokio/src/workspace_link_io.rs`
- So a board tool needs: an MCP tool, an operations family in `collaboration-service`, a port method on `MessageFront`, and `reserve().submit(Caller::Session, SubmissionPayload::Workspace(..))`. A wake tool: the same with `SubmissionPayload::Mail(SetWake | CancelWake | SetAutomation | DisableAutomation)`.
- Agent's judgment: rewrite against main's path. Reference to keep from the branch: the argument-to-operation mapping (`workspace_link_input.rs`, `workspace_link_operations.rs`), answer and refusal wording (`workspace_link_answers.rs`, `link_tool_result.rs`), the post overlay, and the test scenario list under `workspace_link_mapping/`.
- Smallest first slice: `thread_show` (Workspace: Show, immediate). Second: `thread_post` (outbox).
- On main, `message_reply` does not exist; only `message_send`, `message_status`, `message_inbox`.

## 2. What is left of the relay through sign-in

**Main finding: PR 422 removed only the four engine operations and PR 445 only the three approval routes. Five person operations are still served as signed routes on central's private sign-in entry, on both hosts.**

- Still there: five routes under `/organization-admin/v1/` (create-workspace, workspace-lookup, list-workspaces, change-records, revoke-machine-enrollment) in `collaboration-central-core/src/person_request/admin_operations.rs:212-250`; mounted with `forward_admin` in `organization_signin_http.rs:46-61,154-200`; the Workerd allow-list in `collaboration-central-cloudflare/src/organization_signin_link.rs:8-22`; the signed-intent wire type (`AdminOperation`, `OrganizationAdminIntentWire`); `PersonRequestVerifier` on both hosts; the generated TypeScript `contracts/central-sign-in.ts` with the relay's types; schemas, fixtures, the intent signature vector, and conformance tests that drive the signed routes.
- Kept on purpose (internal calls): provision an organization; the organization's standing; role changes and stamp renewal; the decision on a Mac's token; the device-login decision (the owner approving a Mac). The agent classed the device-login decision with the Mac-token decision; **the owner should confirm**.
- On the person link today, both hosts, with tests: list workspaces, create workspace, look up a workspace, read change records, list/read/decide approvals. Client and CLI expose only list workspaces and the three approval calls.
- Not on the person link at all: revoking a Mac's enrollment; the four engine repair operations.
- Plan records against main: DEL-17 ("later") is mostly done by #433 and #435; DEL-16 can now remove the workspace and change-record types; DEL-19 and DEL-20 have nothing on central's side.
- Still to build: revoke a Mac on the person link; client and CLI calls for create, lookup and change records; central telling sign-in when a Mac is removed, with retry; sign-in's pages and CLI onto the websocket; engine repair on the person link if wanted.
- Still to remove, each after its replacement: the five routes and `forward_admin`; the signed-intent types and the verifier; the relay exports, schemas, fixtures and vector; the relay conformance; sign-in's own relay client files. Rename, not remove: the `ApprovalDecide` fingerprint vectors.

## 3. Staging (private records read by the agent; names, ids and addresses withheld)

- Cloudflare pair, central: deployed at `97b37e636` on 25 November, 30 commits behind main (#442, #445, #448 are the central-relevant ones; no migration difference). After that deploy only Cloudflare's own state was verified, no behaviour. The last behaviour seen was on the previous build: the first Mac admitted after a cold reconnect on 25 November.
- "Tear down the rehearsal" (staging DEL-01's one open item): no rehearsal was run; the first attempt became the standing one. Nothing to act on; close as not applicable.
- Cloudflare pair, sign-in: an older sign-in build is deployed on the existing staging host; the owner created an organization and a workspace through it and two Macs enrolled on 24 November; the second Mac's enrollment has since ended. Sign-in main (owners decide approvals, the Router's command-line login) has never been deployed. The person websocket has never been exercised on staging.
- Second Mac pair (attempt a02): step T1 asked of the operator, nothing recorded; T2 to T4 not started.
- Owner-only steps in the records: logging the Cloudflare tool in when its login has expired; Google and GitHub app redirect settings for the second pair; the Turnstile hostname for the second pair; any interactive sign-in, passkey, second factor or Mac approval. A decision page "who agents sign in as on staging" is still open, and every staging proof that needs a person waits on it.
- Agents alone: builds, uploads and read-backs once the Cloudflare tool is logged in (owner: "deploy and do whatever you want for staging"); T1 to T4 on the second Mac.
- Shortest path to one message on the Cloudflare pair: (0) owner decides who agents sign in as; (1) check the Cloudflare login; (2) redeploy central from main; (3) deploy sign-in main; (4) check this Mac's debug Router is enrolled and connected; (5) start a separate debug Router on the second Mac and enroll it (an approval with a second factor); (6) start a session there; (7) send one message and record delivery.

## 4. The old-test map against tests on main (a sample of about 90 of 364 behaviours)

- The map's counts hold: 561 rows; PR 4 122, PR 3 14, later revision 242, removed by the owner 34, stays local 28, old central internals 117, unclear 4. Its reconcile file says #301 actually deleted 625 tests (110 more than the draft).
- Per group, proven at central or the link today: boards some; threads core rules most, subscription/follow/wait delivery little; posts some; inbox single-workspace most, cross-workspace none; project creation what still applies most; roles some; messages most; other little.
- No tool-layer test exists for any board or thread behaviour, because the Mac has no such tools.
- Concepts with no operation in central today: unresolve, thread wait and watch, repositories, the view tools, request effects, the feed, tasks; for wakes and schedules: pause, resume, enable, list, import and export, the one-wake-per-target slot and its replacement rule, runs and summaries.
- One rule on main is the opposite of an old tested behaviour: a role-addressed notice resolves the holder at drain time; the old tests froze the recipient at send.
- **Nothing proves that a wake or schedule fired at central reaches a session on a Mac.** Central's timing, firing, replay, catch-up and recovery are well tested; the link and custody tests contain no wake or schedule.
- Only provable once the Mac's tools exist: each tool's mapping, its refusals with the valid next step, rejection of removed inputs, the same result on both local transports, `message_reply`, the caller's own outgoing overlay for thread posts.

## Not checked by anyone tonight

- Live Cloudflare state and this Mac's current enrollment.
- Sign-in's code beyond a grep.
- Whether main carries a Mac-to-Mac direct message end to end today (messages DEL-02 is "awaiting verification").
- The Cloudflare test twin against the Tokio suite.
- Central operation by operation against the owner's wake, schedule and board designs (the fourth report).

## 5. Central, operation by operation, against the owner's designs (fourth report, arrived later)

**The Lead verified the decisive lines itself:** `fleet-mail/src/queries/read_windowed_page.sql` line 5 selects only `message_kind IN ('direct','notice','deliveryOutcome')`; `central-link-protocol/src/link_delivery.rs` `validate_offer` accepts a system message only if it is a Notice or DeliveryOutcome; `fleet-storage-schema/migrations/central/0002_mail_notices_timers.sql` `automation_wakes(wake_id, target, due_at, text, state, created_at, updated_at)`.

- Every one of the 43 workspace operations and the 6 mail operations has a handler and at least one Tokio integration test, with a Cloudflare twin (counted, not named). Dispatch: `collaboration-central-core/src/workspace_rule_dispatch.rs:29` into the `workspace-rules` crate; directory operations in `workspace_directory_requests.rs`; reads in `workspace_item_reads.rs:85`; mail in `central_mail_requests.rs:45`.
- **A fired wake never reaches a Mac.** `WakeTimer` emits `QueueMessage(MessageBody::Wake)`; `central_timers.rs:35` stores a `mail_messages` row of kind `wake`, state `queued`; the offer query excludes that kind and the link's `Deliver` validation rejects it. Automations do the same with kind `automation`. No test delivers a wake to a Router.
- Wakes against the design of 15 November (S4a requirements and specification): built: an instant on the five-minute grid within seven days, replay by request id, fire once, cancel. Not built: creator, one wake per session and replace, cancel authority (any session may cancel any wake; cancelling a fired wake is refused, the design says it succeeds unchanged), pause, resume, list, show, wait until first fire, delivery mode, expiry and its finish reason, a delivery entity with one retry then retire, history and two-month retention, inspection.
- Schedules and runs: what exists is an "automation", a repeating timed message with a fixed seven-day life (`fleet-timer-policy/src/lib.rs:115-120`), timing At, After, Interval, Cron, catch-up once, disable (terminal). Not built: instructions and history, required expiry, enable, thread ownership, execution mode, import and export, the one-active index, every part of runs. The owner's map line of 20 November ("Main has the schedule timer reducer. It has no full schedule-run reducer") is still true.
- Boards against the owner's decisions of 12 to 20 November: implemented: thread joining and posting rules, the four statuses with computed deliverable status and the closing guards, required descriptions for areas and projects, the backlog's description and closing note, anyone takes the project lead. Not built: the work log changes of 20 November (category column, a status such as superseded, a deliverable field; only a generic reference can point at a deliverable).
- A session on a Mac may send every workspace operation and every mail operation: `WorkspaceCaller::from_machine_link` requires a Session; `fleet-workspace-access/src/workspace_admission.rs:63` checks organization, machine, authority, workspace allowance and that the workspace is active, never the caller kind.
- Not checked by that agent: the Cloudflare test names, the wake model pages d5 to d8, unmerged branches that may hold the parked wake and delivery machines.
