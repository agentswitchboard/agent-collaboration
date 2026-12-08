import {
  defineCheck,
  defineNeed,
  defineRealization,
  defineRule,
} from '../design-sdk.generated.ts';

export default [
  defineRule({
    id: 'R48',
    title: 'Parent sessions answer and pass on approvals from Mac MCP and CLI',
    statement:
      'A parent session lists, reads, decides, and passes on waiting approvals through /mcp/coordination and agent-collaboration approval with bounded 24-hour operation_id replay.',
    serves: ['N4'],
    governedBy: ['D39'],
    cases: [
      {
        given: 'a child approval routed to a live parent session on a Mac',
        expect:
          'approval_list returns Page { items, next } (required nullable next), approval_read returns Request { view }, and approval_decide (ProviderAnswer) or approval_pass_on commits on Central',
      },
      {
        given: 'managed ACP session create/restore via /mcp/coordination (McpSessionAuth) or a per-session shell running agent-collaboration approval with SWITCHBOARD_MCP_BEARER_TOKEN',
        expect:
          'both surfaces dispatch through /mcp/coordination rather than refusing as a retired group',
      },
      {
        given: 'a decide or pass-on reply lost after Central commits, replayed at 24h-1ms, at exact 24h boundary, and past 24h against Central strict created_at > cutoff runtime_request_log window while the session stays live and visible',
        expect:
          'the Mac returns ApprovalLostAnswer::Write { operation_id } (distinct from Read); in-window same caller, operation_id, and intent replay the saved decision or PassedOn { to } without advancing the chain, changed intent against a second visible request returns OperationConflict, and out-of-window or at-deadline calls follow Central visibility-first / deadline-applying semantics',
      },
    ],
  }),

  defineRule({
    id: 'R49',
    title: 'Parent approval calls enforce Hop 1 bearer admission and sealed proof',
    statement:
      'Every parent-session approval call requires a verified Hop 1 bearer caller on both listeners before resolving that session secret from credentials.sqlite.',
    serves: ['N4'],
    governedBy: ['D39', 'initiative/D110', 'initiative/D113'],
    cases: [
      {
        given: 'a bearerless call (unbound or token-bound) versus an invalid or revoked pre-restore bearer after session/load rotation on LoopbackTcp or owner Unix socket',
        expect:
          'invalid or revoked bearers are rejected by HTTP middleware with 401 before dispatch, and bearerless calls are rejected by the approval tool authenticationRequired gate; both run before LocalSessionProofProvider or Central',
      },
      {
        given: 'a verified Hop 1 bearer caller whose session has no Central credential in credentials.sqlite',
        expect:
          'the Mac returns a local missing-proof refusal with zero Central RPCs sent',
      },
      {
        given: 'a Central SessionProofNotAccepted refusal or any successful or failing parent approval call',
        expect:
          'the refusal surfaces at its distinct stage and neither stdout, stderr, MCP output, nor logs contain the Hop 1 bearer token or Central session secret',
      },
    ],
  }),

  defineRule({
    id: 'R50',
    title: 'Parent approval refusals preserve Central outcomes without collapsing',
    statement:
      'Parent-session approval tools preserve PersonRequired, AlreadyDecided, TooLate, NotVisible, Invalid, PassedOn, and OperationConflict with their typed fields intact.',
    serves: ['N4'],
    governedBy: ['D39'],
    cases: [
      {
        given: 'a parent session selecting an OptionLifetime::KeptUntilChanged or OptionLifetime::NotVerified option',
        expect:
          'approval_decide returns typed PersonRequired so the parent can escalate via approval_pass_on',
      },
      {
        given: 'a parent session answering after a person or another session decided, or passing on a valid request',
        expect:
          'approval_decide preserves AlreadyDecided { by, at } or Invalid { reason }, and approval_pass_on preserves PassedOn { to }',
      },
      {
        given: 'a non-destination session calling approval_read or approval_decide with a ProviderAnswer on an existing provider request id',
        expect:
          'the tool returns typed NotVisible without disclosing request existence or offer details (UnprovenCall is excluded from the parent ProviderAnswer input)',
      },
    ],
  }),

  defineRule({
    id: 'R51',
    title: 'Mac announces ApprovalNotice and caps notice admission at the physical link boundary',
    statement:
      'The Mac announces MacCallKind::ApprovalNotice and caps open notices at 8 inside MacCallTable so saturation or shutdown refuses cleanly without closing the link.',
    serves: ['N4'],
    governedBy: ['D40'],
    cases: [
      {
        given: 'an enrolled Mac with approval notice delivery enabled connecting to Central',
        expect:
          'message_unit announces MacCallKind::ApprovalNotice alongside DeliverEnding and any configured schedule or remote-create kinds',
      },
      {
        given: '8 stalled ApprovalNotices plus a 9th notice arriving on the physical link while DeliverEnding, StartScheduleRun, and CreateSession arrive (within the 4,096 seen-correlation bound)',
        expect:
          'MacCallTable refuses the 9th notice at physical admission without consuming the remaining 56 non-notice occupancy slots, keeping the link open while all other MacCall lanes complete before the notice barrier releases (noting even refused notices consume a seen-correlation entry)',
      },
      {
        given: 'live-link notice-lane shutdown while calls are at intake, demux, feeder queue, newly arriving, or racing exact-run Host acceptance across the serialized shutdown/acceptance gate',
        expect:
          'every handoff owns CallAnswer explicitly: calls settled before Host acceptance return LinkCallRefusal::UnknownCall with host_effects == 0, while a call whose exact-run Host acceptance won the gate before shutdown preserves ApprovalNoticeReply::Received on the live link (distinct from physical link death where no reply can be promised)',
      },
    ],
  }),

  defineRule({
    id: 'R52',
    title: 'Approval notices enforce connection and enrollment targeting and answer NotHere when unowned',
    statement:
      'An ApprovalNotice whose physical machine or driver connection/enrollment target mismatches the live link is refused with WrongTarget (with MacCallTable cap-8 taking precedence over driver org/enrollment fencing at capacity), and an unowned or non-live session replies NotHere.',
    serves: ['N4'],
    governedBy: ['D40'],
    cases: [
      {
        given: 'an ApprovalNotice carrying a wrong machine_id (checked at physical MacCallTable admission before cap-8; note ApprovalNotice carries no Router-run field, whereas physical Router-run checks apply to DeliverEnding) OR arriving below cap-8 with a wrong organization_id, stale enrollment_id, or non-current connection',
        expect:
          'wrong machine_id refuses with LinkCallRefusal::WrongTarget even at cap-8; below cap-8, ApprovalNoticeDriver refuses org/enrollment/connection mismatches with LinkCallRefusal::WrongTarget and never invokes ApprovalNoticeDeliveryPort; at cap-8, a valid-machine notice with wrong org/enrollment is refused with LinkCallRefusal::CentralFault at physical admission before driver fencing',
      },
      {
        given: 'an ApprovalNotice targeting a CentralSessionId that is not registered on this Mac (including when CentralSessionId differs from local SessionId)',
        expect:
          'the Mac replies ApprovalNoticeReply::NotHere without touching any other session',
      },
      {
        given: 'an ApprovalNotice targeting a locally registered session that is cold or closed, or a Central-ended parent retained until deadline under initiative/D18',
        expect:
          'the Mac replies ApprovalNoticeReply::NotHere; Central keeps waiting requests pullable via approval_list and re-offers eligible unread notices on reconnect',
      },
    ],
  }),

  defineRule({
    id: 'R53',
    title: 'Owned live parent sessions receive id-only notices with exact-run batched busy drain',
    statement:
      'ApprovalNoticeReply::Received is returned only after exact-run id-only prompt acceptance or retention in that run bounded batched busy-turn queue.',
    serves: ['N4'],
    governedBy: ['D40'],
    cases: [
      {
        given: 'an ApprovalNotice for a live idle parent resolved via authoritative CentralSessionId lookup',
        expect:
          'one id-only prompt naming request_id and the approval tools (zero child offer content) is accepted by that exact owner and generation before replying Received',
      },
      {
        given: 'more than 64 distinct notices plus duplicates arriving while the parent run is busy, followed by turn completion to Idle',
        expect:
          'duplicates coalesce, the first 64 ids are retained with overflowed = true, Received is replied, and one batched prompt drains on Idle instructing the parent to paginate approval_list following Page.next until null',
      },
      {
        given: 'busy-batch drain encountering a retryable busy race versus a definite no-effect rejection, terminal run closure, uncertain submission, or owner/generation replacement',
        expect:
          'a retryable busy race retains the batch for the next Idle boundary; definite no-effect rejection, terminal closure, uncertain submission, or owner replacement clears the batch best-effort (no spin-loop or duplicate replay) while Central preserves pullable state',
      },
    ],
  }),

  defineRealization({
    id: 'M1',
    title: 'Shared approval coordination tool port contract with lost-write operation_id',
    statement:
      'switchboard-coordination-ports::approval_tools defines ProviderAnswer inputs, full Central reply shapes, and ApprovalLostAnswer::Write { operation_id } shared by /mcp/coordination and the CLI.',
    realizes: ['R48', 'R50'],
    governedBy: ['D39'],
  }),

  defineRealization({
    id: 'M2',
    title: 'Fail-closed Hop 1 caller gate and ApprovalCoordinator over credentials.sqlite',
    statement:
      'collaboration-mcp requires verified McpAuthenticatedCaller::Session on all four approval tools on both listeners (fed by rotated McpSessionAuth for managed ACP sessions or production SWITCHBOARD_MCP_BEARER_TOKEN in CollaborationClient for per-session shells), and ApprovalCoordinator invokes Central RPCs via LocalSessionProofProvider.',
    realizes: ['R48', 'R49', 'R50'],
    governedBy: ['D39', 'initiative/D110', 'initiative/D113'],
  }),

  defineRealization({
    id: 'M3',
    title: 'MCP /mcp/coordination approval tools and un-retired production approval CLI group',
    statement:
      'collaboration-mcp mounts approval_list, approval_read, approval_decide, and approval_pass_on on /mcp/coordination and agent-collaboration un-retires approval using the production Hop 1 bearer client.',
    realizes: ['R48'],
    governedBy: ['D39'],
  }),

  defineRealization({
    id: 'M4',
    title: 'Physical MacCallTable cap-8 notice admission, full shutdown drainage, and enrollment fence',
    statement:
      'MacCallTable caps open ApprovalNotice calls at 8 before charging the remaining 56 link slots, message_unit announces ApprovalNotice, demux and ApprovalNoticeDriver explicitly refuse queued, in-flight, and newly arriving calls on shutdown, and ApprovalNoticeDriver verifies live connection and enrollment.',
    realizes: ['R51', 'R52'],
    governedBy: ['D40'],
  }),

  defineRealization({
    id: 'M5',
    title: 'Authoritative CentralSessionId lookup and exact-run batched busy-turn notice queue',
    statement:
      'ExternalProviderSupervisor resolves CentralSessionId via credentials/session store to the exact live (SessionRef, owner, generation), submits idle id-only notices immediately, and drains cap-64 plus overflowed (follow Page.next until null) busy notices as one batched prompt with explicit retryable-retain versus terminal/uncertain-clear rules.',
    realizes: ['R52', 'R53'],
    governedBy: ['D40'],
  }),

  defineCheck({
    id: 'V13',
    title: 'Managed MCP create/restore, production CLI round-trip, 4-stage auth/refusal checks, and lost-write replay',
    statement:
      'Managed ACP create and restore over /mcp/coordination plus the real agent-collaboration approval binary pass full round-trip, reject bearerless/stale/spoofed callers before proof lookup, preserve every Central outcome, and replay both lost decide and lost pass-on writes cleanly.',
    checks: ['R48', 'R49', 'R50'],
    journey:
      'needed: managed ACP create/restore /mcp/coordination + real agent-collaboration approval CLI integration suite against live Tokio Central (lasting)',
    unverified:
      'CLI tests exercise externally provisioned SWITCHBOARD_MCP_BEARER_TOKEN (no in-Router shell env provisioner for shared-process ACP); live Claude/Cursor parent-child staging round-trip on Cloudflare Workers remains queued post-merge.',
    cases: [
      {
        given: 'a managed ACP parent session across session/new and session/load (rotated McpSessionAuth) plus the real agent-collaboration approval binary with externally provisioned SWITCHBOARD_MCP_BEARER_TOKEN',
        expect:
          'both surfaces pass list/read/decide/pass-on (including required nullable next, AlreadyDecided { by, at }, PassedOn { to }, KeptUntilChanged/NotVerified PersonRequired), the old pre-restore bearer receives HTTP 401 before dispatch (proof_provider_calls == 0), and zero bearer or Central secret canaries appear in outputs or logs',
      },
      {
        given: 'four distinct refusal stages: (a) missing bearer (unbound or token-bound) hitting approval tool authenticationRequired and invalid/cross-session bearer hitting HTTP 401 or caller mismatch on both listeners, (b) missing local credentials.sqlite proof, (c) Central SessionProofNotAccepted, and (d) unrelated session approval_read',
        expect:
          'stage (a) refuses with proof_provider_calls == 0 and central_calls == 0, stage (b) refuses with central_calls == 0, stage (c) surfaces SessionProofNotAccepted, and stage (d) returns NotVisible',
      },
      {
        given: 'independent fixtures for lost-reply approval_decide and approval_pass_on (omitted operation_id) replayed at 24h-1ms, exact 24h equality, and >24h against runtime_request_log (strict created_at > cutoff), plus changed-intent replay against a second visible request (and hidden ID tested separately as NotVisible)',
        expect:
          'each lost write returns ApprovalLostAnswer::Write { operation_id }; at 24h-1ms same-intent replay returns the exact retained SavedDecision or PassedOn { to } with zero new destinations and the original retained row unchanged; at exact 24h equality and >24h the call executes fresh (AlreadyDecided { by, at } on the decided request or TooLate on a timed-out pass-on with its fresh receipt and zero extra destination); changed-intent replay against a second visible request returns OperationConflict while hidden ID returns NotVisible',
      },
    ],
  }),

  defineCheck({
    id: 'V14',
    title: 'Physical MacCallTable cap-8 isolation, serialized shutdown-vs-Host acceptance ordering, admission precedence, and seen-correlation bound',
    statement:
      'On the shared link, 8 stalled notices protect 56 non-notice occupancy slots, one serialized ordering point decides live-link shutdown vs exact-run Host acceptance with matching wire reply and Host effect counts, admission precedence holds, and duplicate/seen-limit behavior holds.',
    checks: ['R51', 'R52'],
    journey:
      'needed: switchboard-central-link MacCallTable + switchboard-message-system mac_call_demux/approval_notice_driver shared-link integration tests (lasting)',
    unverified:
      'Existing DEL-06 conformance uses a scripted peer rather than a real Mac; live Mac-to-Cloudflare-Worker reconnect re-delivery remains pending post-merge staging verification.',
    cases: [
      {
        given: '8 ApprovalNotices held at a deterministic barrier on the shared link plus a 9th notice (and separately a wrong-machine notice vs valid-machine wrong-enrollment notice at capacity) while DeliverEnding, StartScheduleRun, and CreateSession arrive, mixed full occupancy, slot reuse after settlement, duplicate correlations, and the 4,096 seen-correlation limit (per R51/R52)',
        expect:
          'mac_call_lane.rs precedence holds: duplicate -> 4,096 seen limit (CloseConnection) -> unannounced kind (UnknownCall) -> physical machine/run fence (WrongTarget; machine_id for ApprovalNotice which carries no Router-run field, machine+run for DeliverEnding — wins even at cap-8) -> ApprovalNotice cap-8 (CentralFault, wins before shared 64-open limit and before driver org/enrollment fence per R52) -> shared 64-open limit (CloseConnection); other lanes complete before barrier release and reuse settled slots',
      },
      {
        given: 'live-link notice-lane shutdown forced in BOTH orders against exact-run Host acceptance across the R51 serialized gate (shutdown wins gate before Host acceptance vs Host acceptance wins gate before shutdown) plus failed feeder enqueue and queued feeder calls',
        expect:
          'when shutdown wins before Host acceptance, wire replies UnknownCall and host_effects == 0; when Host acceptance wins before shutdown, wire replies Received on the live link and host_effects == 1; failed transfers return or settle CallAnswer cleanly without closing the live link',
      },
      {
        given: 'an ApprovalNotice below cap-8 targeting a wrong organization_id, stale enrollment_id, non-current connection, unregistered CentralSessionId, or locally closed session',
        expect:
          'enrollment/org/connection mismatches refuse with LinkCallRefusal::WrongTarget (delivery port calls == 0); unregistered or closed sessions reply ApprovalNoticeReply::NotHere without affecting any live session',
      },
    ],
  }),

  defineCheck({
    id: 'V15',
    title: 'Authoritative CentralSessionId resolution, cap-64 deduplicated overflow merge, eligible-unread reconnect re-offer, and replacement races',
    statement:
      'ExternalProviderSupervisor resolves distinct CentralSessionId vs local SessionId, merges returned busy-race snapshots with new arrivals inside cap-64 + overflowed, proves unread still-Waiting unexpired reconnect re-offer alongside a committed-read control, and fences replacement races.',
    checks: ['R52', 'R53'],
    journey:
      'needed: codex-router-host approval_notice_delivery integration suite with scripted provider turns, reconnect re-offer, and >100-item Central pagination fixture (lasting)',
    unverified:
      'Live third-party ACP agent comprehension of the batched notice text is verified on staging rather than deterministic Host tests.',
    cases: [
      {
        given: 'a live idle parent whose CentralSessionId intentionally differs from its local SessionId',
        expect:
          'authoritative CentralSessionId lookup targets the right run, submits an id-only prompt (zero child offer text), and replies Received; a wrong build converting CentralSessionId as a local SessionId fails',
      },
      {
        given: '105 distinct notices plus duplicates arriving while busy, followed by Idle drain and approval_list pagination, AND a composed reconnect recovery test with TWO acknowledged busy requests (one read, one unread still-Waiting unexpired control), RAM loss, and reconnect',
        expect:
          'first 64 ids are retained with overflowed = true, one batched prompt drains on Idle carrying the follow-Page.next-until-null hint, paginating approval_list reaches items 101..105, and on reconnect after RAM loss the unread still-Waiting unexpired control re-offers while the committed-read request is suppressed',
      },
      {
        given: 'a full 64-ID drain snapshot encountering a retryable busy race while fresh notices arrive during drain, plus definite no-effect rejection, uncertain/terminal failure, and submission racing owner/generation replacement',
        expect:
          'the returned snapshot merges with fresh arrivals into one deduplicated cap-64 buffer setting overflowed = true when unique count exceeds 64; definite no-effect and uncertain/terminal drain clear only that generation without spin-looping; and an older generation batch can never reach a replacement run or discard the new generation queue',
      },
    ],
  }),
];
