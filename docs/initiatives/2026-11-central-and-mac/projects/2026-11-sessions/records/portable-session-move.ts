import { defineNeed, defineRule, defineRealization, defineCheck } from '../design-sdk.generated.ts';

export default [
  defineNeed({
    id: 'U16',
    title: 'An active session can move between machines of the same user and workspace without losing identity',
    statement:
      'Owners can recover sessions on a replacement machine and operators can drive live-session move primitives within the same workspace and user while preserving Central identity, wakes, schedules, and approvals.',
    governedBy: ['initiative/D111', 'initiative/D114'],
  }),

  defineRule({
    id: 'R51',
    title: 'Sessions record an immutable owner_person_id distinct from recovery authorizer and enforce same-user and same-workspace invariants',
    statement:
      'Central records immutable owner_person_id on actor_machine_sessions (distinct from Option A recovery authorizer; mapping settled by D87) and refuses any Option A or Option B move whose destination owner differs or lacks workspace allowance.',
    governedBy: ['initiative/D111', 'initiative/D114', 'D87'],
    serves: ['U6', 'U16'],
  }),

  defineRule({
    id: 'R52',
    title: 'Healthy machines authorize live handoff in one transaction with staged F9 confirmation and strict replay equivalence',
    statement:
      'AuthorizeLiveSessionMoveRpc verifies active attachment and live secret (refusing MissingSecret/InvalidSecret), commits F9 confirmation only on admitted issue, snapshots continuous floor and allowance witnesses, and refuses expired or post-move stale replays without renewing authority.',
    governedBy: ['initiative/D114', 'D87', 'D88'],
    serves: ['U4', 'U16'],
  }),

  defineRule({
    id: 'R53',
    title: 'ReattachSessionRpc binds expected_central_session_id, revalidates continuous standing, and separates verification from post-activation readiness',
    statement:
      'ReattachSessionRpc checks expected_central_session_id transactionally before consuming any authorization, revalidates continuous floor and allowance witnesses, returns authoritative metadata, and pairs VerifyAttachmentCurrentRpc (pre-activation) with SignalSessionReadyRpc (post-activation redelivery).',
    governedBy: ['initiative/D111', 'initiative/D114', 'D88'],
    serves: ['U1', 'U4', 'U16'],
  }),

  defineRule({
    id: 'R54',
    title: 'Mac B verifies attachment before activating Hop 1 custody, then signals readiness while preserving S4b retry policy',
    statement:
      'Mac B serializes same-session pre-flight, confirms VerifyAttachmentCurrentRpc before flipping Adopting to Adopted and activating Hop 1 custody, then emits SignalSessionReadyRpc for mail/wake/notice redelivery while preserving settled S4b retry/miss policy.',
    governedBy: ['initiative/D110', 'initiative/D111', 'initiative/D113', 'D89'],
    serves: ['U4', 'U16'],
  }),

  defineRule({
    id: 'R55',
    title: 'Mac A verifies exact former-attachment history before generation-pinned cleanup and never calls EndFleetSessionRpc',
    statement:
      'Mac A calls actor_session_attachment_history-scoped VerifyAttachmentRetiredRpc and deletes only the retired generation’s credential, provider row, and exact Hop 1 lease on affirmative Superseded or Ended (never calling EndFleetSessionRpc), sparing later A -> B -> A generations.',
    governedBy: ['initiative/D111', 'initiative/D114', 'D89'],
    serves: ['U6', 'U12', 'U16'],
  }),

  defineRule({
    id: 'R56',
    title: 'Owner recovery CLI and Host operator socket expose closed non-secret move primitives with explicit lost-secret and superseded replies',
    statement:
      'codex-router central session authorize-reattach and Host Unix operator socket primitives expose closed non-secret replies distinguishing NotSent, Refused, Busy, OutcomeUnknown, SupersededBeforeReady, and SecretLostRequiresOwnerRecovery without exposing Central or Hop 1 secrets.',
    governedBy: ['initiative/D111', 'initiative/D114', 'D88', 'D89'],
    serves: ['U16'],
  }),

  defineRealization({
    id: 'M2',
    title: 'Central forward migration with transactional Tokio/Workerd pre-commit UUIDv7 validator, attachment history, and continuous witnesses',
    statement:
      'Add the next sequential Central migration backfilling owner_person_id and actor_session_attachment_history, run one-time validate_and_seed_del21_migration inside Tokio and Workerd migration transactions only when applying DEL-21 (never on later reopens), and store floor/allowance witnesses.',
    realizes: ['R51', 'R52', 'R55'],
  }),

  defineRealization({
    id: 'M3',
    title: 'AuthorizeLiveSessionMoveRpc, VerifyAttachmentCurrentRpc, SignalSessionReadyRpc, history-scoped VerifyAttachmentRetiredRpc, and bound ReattachSessionRpc',
    statement:
      'Add expected_central_session_id to ReattachSessionRpc, wire AuthorizeLiveSessionMoveRpc (staged F9), read-only VerifyAttachmentCurrentRpc (pre-activation), post-activation SignalSessionReadyRpc (mail/wake/approval redelivery), and attachment-history-scoped VerifyAttachmentRetiredRpc.',
    realizes: ['R51', 'R52', 'R53', 'R55'],
  }),

  defineRealization({
    id: 'M4',
    title: 'Mac B serialized same-session pre-flight, verify-then-activate-then-signal adoption, restart reconciliation, and S4b policy preservation',
    statement:
      'Upgrade switchboard-session-store with attachment_generation (pre-upgrade Registered -> 1), ReattachAttempt, and Adopting/Adopted/MovedAway codecs; verify VerifyAttachmentCurrentRpc before activating Hop 1 custody and emitting SignalSessionReadyRpc while preserving settled S4b retry/miss rules.',
    realizes: ['R53', 'R54'],
  }),

  defineRealization({
    id: 'M5',
    title: 'Mac A live-move initiation and attachment-history-verified generation-pinned local retirement',
    statement:
      'Implement authorize_live_session_move and retire_moved_session requiring affirmative Superseded/Ended from attachment-history-scoped VerifyAttachmentRetiredRpc before delete_session_credential_if_generation, generation-guarded MovedAway update, and SessionMcpTokenRegistry::revoke_lease (strictly forbidding EndFleetSessionRpc).',
    realizes: ['R52', 'R55'],
  }),

  defineRealization({
    id: 'M6',
    title: 'Owner authorize-reattach CLI/client and closed non-secret Host Unix operator socket move primitives',
    statement:
      'Add authorize_session_reattachment to central-person-link-client and codex-router central CLI plus closed typed OperatorRequest/OperatorReply move primitives binding expected_central_session_id through ReattachSessionRpc and distinguishing NotSent, Refused, Busy, OutcomeUnknown, SupersededBeforeReady, and SecretLostRequiresOwnerRecovery.',
    realizes: ['R56'],
  }),

  defineCheck({
    id: 'V17',
    title: 'Owner invariant, staged F9 race, replay order, and continuous floor & allowance witness revalidation on both hosts',
    statement:
      'Dual-host Tokio and Cloudflare Workerd tests prove D87-governed owner separation, staged F9 commit-on-admit only, stale post-move replay refusal, and both withdrawal-only and withdraw-then-restore continuous standing checks.',
    journey: 'portable-session-move-verification.html#del-21',
    unverified: 'Planned — unbuilt on main (6766fecb1). Owner-mapping fixtures remain conditional on D87 owner choice; hosted Cloudflare migration verified separately.',
    cases: [
      {
        given: 'a session owned by P1 in Workspace W1 (with distinct Org Owner P_owner authorizing Option A) targeting a machine owned by P2 versus P1 with W1 disallowed versus P1 with W1 allowed (conditional on D87 choice: approver-based mapping vs explicit assigned_owner_person_id)',
        expect:
          'both Option A and Option B refuse cross-owner moves (OwnerMismatch) and disallowed workspaces (WorkspaceNotAllowed) while permitting same-owner allowed targets, keeping recovery authorizer, session owner, and destination owner distinct (rejects conflating recovery authorizer with owner)',
      },
      {
        given: 'an Unconfirmed generation-1 session where (a) AuthorizeLiveSessionMoveRpc is refused for WorkspaceNotAllowed/OwnerMismatch/InvalidTtl, (b) AuthorizeLiveSessionMoveRpc races Register(CrashRecovery) in BOTH commit orders, (c) calls supply PresentedSessionSecret::Nothing or wrong secret, and (d) exact issue operation_id is replayed while unexpired, after expiry, and after a completed move',
        expect:
          'refused issue rolls back with ZERO F9 confirmation and ZERO grant writes; admitted authorize-first confirms F9 so CrashRecovery cannot rotate; crash-recovery-first rotates so stale authorize fails InvalidSecret; Nothing fails MissingSecret; unexpired replay returns retained metadata without renewing TTL, expired replay returns AuthorizationExpired, and post-move replay fails WrongAttachment/StaleAttachmentGeneration at live-proof gate (rejects confirming refused issues or unreachable replay refusals)',
      },
      {
        given: 'a valid Option B authorization issued for Mac A -> Mac B, then BEFORE Mac B claims ReattachSessionRpc exactly ONE standing fact is mutated per case: (a) source allowance withdrawn alone, (b) source allowance withdrawn AND restored (new change_request_id), (c) source enrollment revoked, (d) target allowance withdrawn alone AND withdrawn-then-restored, (e) org or owner person floor revision bumped (revoke + reinstate), PLUS Option A recovery from a revoked source enrollment',
        expect:
          'every mutated Option B claim — including withdraw-then-restore and revoke-then-reinstate — is refused under exact precedence (SourceStandingChanged, WorkspaceNotAllowed, OwnerStandingChanged) with zero consumption or attachment change; Option A recovery from a revoked/detached source enrollment still succeeds (rejects point-in-time-only checks or broken Option A recovery)',
      },
    ],
    checks: ['R51', 'R52', 'R53'],
  }),

  defineCheck({
    id: 'V18',
    title: 'Verify-then-activate-then-signal delivery, S4b RetryDue/Missed fidelity, superseded-reply abort, A -> B -> A return, and exact-history Mac A retirement',
    statement:
      'Dual-host and dual-Mac tests prove verify-then-activate-then-signal same-link redelivery, S4b RetryDue and last-attempt Missed fidelity, superseded-reply abort, A -> B -> A return, and exact-history Mac A retirement.',
    journey: 'portable-session-move-verification.html#del-21',
    unverified: 'Planned — unbuilt on main (6766fecb1). Real two-machine Tailnet staging journey verified after local dual-Mac proof.',
    cases: [
      {
        given: 'an Active session (gen 1) on Mac A with queued mail, S4a wake, pending parent approval notice, and S4b schedule runs (one with retries remaining just before RetryDue, and a separate run at its last allowed attempt) moved to Mac B (gen 2): (a) pause AFTER VerifyAttachmentCurrentRpc confirms Current and BEFORE B activates, then activate B and emit SignalSessionReadyRpc on the SAME connection (plus lost-ack/duplicate signal); AND (b) in a second run, pause AFTER VerifyAttachmentCurrentRpc confirms Current and BEFORE B activates, commit Option A gen 3 elsewhere, then let B activate and emit SignalSessionReadyRpc(gen 2)',
        expect:
          'in (a) VerifyAttachmentCurrentRpc does NOT prematurely redrive work before B activates; mail/wake/approval deliver on the same connection upon SignalSessionReadyRpc alongside a real Hop 1 call with zero duplicate work on retry; S4b StartFailed(SessionBusy) respects RetryDue (no early take-up) and settles Missed honestly at the last attempt; in (b) SignalSessionReadyRpc(gen 2) returns WrongAttachment with zero redrive, Mac B withholds AdoptedSession (returning SupersededBeforeReady), deletes only gen-2 credential, marks gen-2 row MovedAway, and revokes only gen-2 Hop 1 lease leaving zero usable stale local binding (rejects premature redrive, early S4b take-up, or uncleaned post-activation stale binding)',
      },
      {
        given: '(a) Mac A -> Mac B (gen 2) -> Mac A (gen 3) returning to the EXACT SAME agent_session_id on A when gen-1 is present (confirmed Superseded) AND when MovedAway is present, PLUS same-Mac Option A recovery after re-enrollment (E1 -> E2) with the old EnrollmentEnded provider row retained at that exact address, PLUS refusal of a foreign occupant; (b) premature RetireMovedSession before claim/after refused claim, PLUS VerifyAttachmentRetiredRpc called by an unrelated machine, by the same machine under a DIFFERENT enrollment, and for a NEVER-HELD generation; (c) stale gen-1 secret proof AND stale gen-1 EndFleetSessionRpc',
        expect:
          '(a) serialized pre-flight permits same-session return over MovedAway, Central-Superseded same-enrollment gen 1, AND old-enrollment EnrollmentEnded rows (replacing cleanly on E2 without querying VerifyAttachmentRetiredRpc under E2, touching foreign bindings, or emitting EndFleetSessionRpc) while refusing foreign occupants (AddressOccupiedByForeignSession); (b) premature retirement gets StillCurrent, unrelated/different-enrollment/never-held calls get NotAuthorizedOrNotFound, and delayed gen-1 retirement spares gen 3 without calling EndFleetSessionRpc; (c) Central refuses stale secret proof and separately refuses stale EndFleetSessionRpc (rejects blocking D111 same-Mac re-enrollment recovery, weak machine-only scope, or premature deletion)',
      },
      {
        given: 'a pre-upgrade Mac Registered row reopened onto the new store, PLUS Mac B tested at ALL FOUR failure cuts: (1) post-commit reply hold on Central while Option A advances to gen 3 elsewhere before the held gen-2 reply reaches the SAME B enrollment; (2) crash after Central commits and before credentials.sqlite commits; (3) crash after credentials.sqlite commits and before Adopting/Adopted commits (including when gen 2 was superseded before restart); (4) crash after Adopted commits and before SignalSessionReadyRpc ack',
        expect:
          'pre-upgrade Registered row opens with attachment_generation = 1; in (1) and superseded-(3), VerifyAttachmentCurrentRpc returns WrongAttachment so Mac B aborts adoption, deletes gen-2 credential, publishes ZERO usable provider state or Hop 1 custody, and returns SupersededBeforeReady; in (2) retry returns SecretLostRequiresOwnerRecovery; in non-superseded (3) & (4) restart verifies current attachment, finishes activation and post-activation SignalSessionReadyRpc with zero secrets in provider-operations.sqlite (rejects activating superseded replies or stranding crash cuts)',
      },
    ],
    checks: ['R53', 'R54', 'R55'],
  }),

  defineCheck({
    id: 'V19',
    title: 'Option A CLI, crossed-handle Central refusal, three-way lost-reply retry, and secret non-disclosure',
    statement:
      'Integration tests across central-person-link-client, codex-router CLI, and Host Unix operator socket verify Option A 2FA/floors, transactional crossed-handle refusal at unused destinations, three-way lost-reply retry, and zero Central or Hop 1 secret leakage.',
    journey: 'portable-session-move-verification.html#del-21',
    unverified: 'Planned — unbuilt on main (6766fecb1).',
    cases: [
      {
        given: 'Owner running codex-router central session authorize-reattach with fresh 900s 2FA vs missing 2FA vs bumped floor, then Mac B running Host operator socket ReattachSession carrying expected_central_session_id (including a crossed-handle test where a valid authorization handle for session Y is paired with expected_central_session_id = X at an otherwise valid, unused destination)',
        expect:
          'missing 2FA returns SecondFactorRequired; stale floor fails reconnect; crossed-handle ReattachSessionRpc is refused transactionally by Central (TargetMismatch) with ZERO secret rotation on Y and ZERO grant consumption; valid run returns non-secret authorization_id and AdoptedSession with ZERO Central SessionSecret or Hop 1 MCP bearer token substrings in raw socket frames, CLI output, or logs (rejects unbound expected_central_session_id or secret leakage)',
      },
      {
        given: 'operator primitives AuthorizeLiveSessionMove -> ReattachSession -> RetireMovedSession exercised across normal completion, busy session, link-down NotSent, domain Refused, SupersededBeforeReady, and all THREE lost-reply retry paths (not committed on Central, committed with usable local credential, and committed but secret lost before credentials.sqlite save)',
        expect:
          'every path returns its exact closed non-secret variant (AuthorizedMove, AdoptedSession, RetiredMovedSession, NotSent, Refused, Busy, OutcomeUnknown, SupersededBeforeReady, SecretLostRequiresOwnerRecovery) with zero false promise of secret resend on consumed authorizations (rejects collapsed errors or broken lost-secret recovery)',
      },
      {
        given: 'Mac B ReattachSession invoked with Keychain/DataKeyCustody unavailable OR with target_agent_session_id occupied by a FOREIGN central_session_id versus a MovedAway, old-enrollment EnrollmentEnded, or Central-Superseded lower-gen row of the SAME expected_central_session_id',
        expect:
          'Keychain unavailable and foreign occupant fail closed in serialized pre-flight (NotSent / AddressOccupiedByForeignSession) BEFORE sending ReattachSessionRpc; same-session MovedAway, old-enrollment EnrollmentEnded (same-Mac Option A re-enrollment recovery), and Superseded predecessors proceed to claim and adopt cleanly without emitting EndFleetSessionRpc (rejects blocking same-Mac re-enrollment recovery or foreign overwrite)',
      },
    ],
    checks: ['R54', 'R55', 'R56'],
  }),

  defineCheck({
    id: 'V20',
    title: 'Tokio & Workerd transactional migration reopen, canonical UUIDv7 pre-commit rollback, probe-collision red-check, and TTL boundaries',
    statement:
      'Dual-host tests run the transactional migrator plus one-time validate_and_seed_del21_migration on predecessor stores, prove post-Option-B no-op reopen preserves history, verify atomic rollback on malformed rows, prove probe-collision failure, and check TTL boundaries.',
    journey: 'portable-session-move-verification.html#del-21',
    unverified: 'Planned — unbuilt on main (6766fecb1). Owner backfill fixtures remain conditional on D87; SQL-only probe stays distinct from full Tokio/Workerd host reopen and hosted Cloudflare production migration.',
    cases: [
      {
        given: 'both a clean empty AND a populated production-only predecessor Central store (excluding test-support probe by identity, holding active, detached, and a multi-move session gen 1 -> gen 2 -> gen 3 with two consumed Option A grants PLUS one issued-but-unconsumed Option A grant), closed and reopened through Tokio SqliteObjectStore and Workerd statement_store::migrate — FOLLOWED BY a live Option B move (gen 1 -> gen 2, zero consumed Option A grant), then closing and reopening the already-migrated store with zero pending migrations on BOTH hosts',
        expect:
          'initial upgrade plus one-time validate_and_seed_del21_migration commits atomically with zero probe in _sqlx_migrations, populates owner_person_id strictly from (launch_enrollment_id, launch_machine_id), reconstructs full actor_session_attachment_history (gen 1 from launch + gen 2 & gen 3 from consumed grants, ZERO row for unconsumed grant) so gen 1 and gen 2 return Superseded while unconsumed returns NotAuthorizedOrNotFound; AFTER the Option B move, closing and reopening with zero pending migrations skips legacy reconstruction, succeeds cleanly, leaves all persisted actor_session_attachment_history rows and UUIDv7 history_ids unchanged, and former Option-B gen 1 still returns Superseded; a separate intended-red fixture containing the predecessor probe at the occupied version fails migration as expected (rejects re-running Option-A reconstruction on reopen, current-enrollment substitution, or masked probe collisions)',
      },
      {
        given: 'malformed historical rows in predecessor actor_machine_sessions or conflicting/gapped pre-upgrade Option A history: (a) missing approval, (b) wrong-machine approval, (c) empty approved_by_person_id, (d) a 36-character noncanonical or wrong-version UUID (e.g. UUIDv4), and (e) a moved session whose consumed Option A grants have a generation gap or disagree with current_machine_id/current_enrollment_id, opened on BOTH Tokio and Workerd',
        expect:
          'one-time validate_and_seed_del21_migration runs inside the migration transaction on both hosts and rolls back BOTH the DDL (no owner_person_id column or new tables committed) AND the _sqlx_migrations receipt without silently normalizing invalid strings or accepting incomplete history (rejects post-open validation, weak length-36 checks, or silent history gaps)',
      },
      {
        given: 'corrupt state in actor_session_live_move_authorizations, invalid ttl_seconds (0 or 601), claim at valid_until_ms - 1 vs exact valid_until_ms, and fault-injected dual-table authorization_id collision',
        expect:
          'corrupt state and dual-table collision fail loudly with corrupt(...); invalid TTL returns InvalidTtl; claim succeeds at valid_until_ms - 1 and fails AuthorizationExpired at exact valid_until_ms (rejects silent fallback or off-by-one TTL)',
      },
    ],
    checks: ['R51', 'R52', 'R53'],
  }),
];
