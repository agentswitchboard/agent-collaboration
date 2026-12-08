import { defineDesign, defineNeed, defineRule, defineRealization, defineCheck } from './design-sdk.generated.ts';

export default defineDesign({
  pages: [
    { id: 'overview', title: 'Wakes across central', href: 'overview.html', icon: 'file' },
    { id: 'home', title: 'Wakes across central (19 Nov 8a)', href: 'index.html', icon: 'file' },
    { id: 'initiative', title: 'Central and the Mac: the initiative', href: '../../index.html', icon: 'folder' },
  ],
  mapGroups: [],
  acceptances: [
    {
      deliverableId: 'DEL-01',
      build: 'cd0659f220316dc1373e07f8cbeb9d8cf53343c5',
      evidence: '../../work-logs/2026-11-30-prod-cutover-and-m2-kickoff.html#receipt-wakes-del-01',
    },
    {
      deliverableId: 'DEL-02',
      build: '6766fecb1dd175a9979401e2e862b313edbb6122',
      evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23fca-2690-7e90-958b-acc59d871c3c',
    },
  ],
  records: [
    defineNeed({
      id: 'N1',
      title: 'Agents schedule and receive reliable wakes across Macs through Central',
      statement: 'Agents set, inspect, list, cancel, and receive wakes across Macs through Central without silent drops or local-only timers.',
    }),
    defineRule({
      id: 'R1',
      title: 'Central persists wakes and fires due wake rows atomically',
      statement: 'Central stores wake records, supports SetWake and CancelWake, and fires due wakes into Central mail storage atomically.',
      governedBy: ['initiative/D87'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M1',
      title: 'Central wake storage tables and timer-plan base on main',
      statement: 'The automation_wakes table, SetWake and CancelWake handlers, and timer plans on main provide Central wake persistence.',
      realizes: ['R1'],
    }),
    defineCheck({
      id: 'V1',
      title: 'Central wake storage and timer-firing parity on Tokio and Cloudflare',
      statement: 'Tokio and Cloudflare tests verify wake persistence, cancellation, and due-time firing inside Central storage.',
      journey: 'index.html#DEL-01',
      unverified: 'Fired wakes are currently stored in mail_messages without Central-to-Mac link offers, and formal Lead verification of the base remains open.',
      cases: [
        {
          given: 'a SetWake operation submitted for a known session with a future due time',
          expect: 'Central persists the wake row, does not fire before the engine look-ahead window opens (due_at - DueBatchPolicy::DEFAULT.look_ahead, 50 s per owner-decisions.md:279), and an eligible due batch fires it once when the injected clock enters the look-ahead window',
        },
        {
          given: 'a CancelWake operation submitted before the wake fires',
          expect: 'Central transitions the wake to cancelled and creates no fired wake record at due_at',
        },
        {
          given: 'a SetWake targeting an unknown session on main',
          expect: 'Central refuses the request explicitly rather than silently storing an undeliverable wake',
        },
      ],
      checks: ['R1'],
    }),
    defineRule({
      id: 'R2',
      title: 'Central delivers fired wakes across the link with all 11 S4a operations, Central keep-warm, and portable session routing',
      statement: 'Central offers fired wakes over the link dynamically via portable central_session_id -> current host attachment (surviving ReattachSession per initiative/D111), serves all 11 S4a operations with jiff 1 time rules, enforces CO1 and CO2, owns prompt-cache keep-warm defaults/overrides (initiative/D99), and serves real Claude, Cursor, and Antigravity ACP sessions proven on fresh two-Mac staging before prod cutover (initiative/D113).',
      governedBy: ['D1', 'D2', 'initiative/D86', 'initiative/D87', 'initiative/D99', 'initiative/D111', 'initiative/D113'],
      serves: ['N1'],
    }),
    defineRealization({
      id: 'M2',
      title: 'Central-to-Mac wake delivery offer, S4a tool surface, and Central-owned keep-warm contract',
      statement: 'Central link wake offers, the 11 S4a MCP and CLI operations, jiff 1 calendar rules, and Central compiled provider/harness keep-warm defaults plus sparse SQL keep_warm_overrides (initiative/D99) deliver cross-Mac wakes.',
      realizes: ['R2'],
    }),
    defineCheck({
      id: 'V2',
      title: 'Cross-Mac wake delivery (Goal #1), portable ReattachSession routing, S4a contract, CO1-CO2, and keep-warm proofs',
      statement: 'Fresh two-Mac staging (a02 Tokio + a03 Cloudflare) and integration journeys prove M2 Goal #1 real-session wake delivery across Claude, Cursor, and Antigravity ACP with Hop 1 per-session MCP proof and Central-authenticated create_admitted() intake (initiative/D113), wake preservation across Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc on portable central_session_id (initiative/D111), all 11 S4a operations, jiff 1 rules, CO1 and CO2, and Central-owned compiled keep-warm defaults with sparse SQL overrides.',
      journey: 'index.html#DEL-02',
      unverified: 'Active M2 Goal #1 priority (initiative/D113): required on fresh a02 (Tokio) + a03 (Cloudflare) staging before prod Central cutover and Homebrew v0.1.180 (D99 settled: Central compiled defaults + sparse Central SQL keep_warm_overrides).',
      cases: [
        {
          given: 'an agent on Mac A setting a wake targeting real Claude, Cursor, and Antigravity ACP sessions on Mac B via Hop 1 per-session MCP proof and Central-authenticated create_admitted() intake across fresh a02 (Tokio) + a03 (Cloudflare) staging (initiative/D113)',
          expect: 'Central fires the wake, offers it over the link dynamically via portable central_session_id -> current host attachment, Mac B hands it to the real session, and Central records the delivery outcome before prod cutover and v0.1.180',
        },
        {
          given: 'a session with a pending wake re-attached to a new enrollment or VM via Owner-authorized AuthorizeSessionReattachmentRpc + ReattachSessionRpc (initiative/D111)',
          expect: 'the pending wake survives re-attachment attached to portable central_session_id, fires to the new current_machine_id / current_enrollment_id, and never delivers to the fenced prior host',
        },
        {
          given: 'all 11 S4a wake operations (d5 through d10) invoked through MCP and CLI with jiff 1 timestamps',
          expect: 'set, list, show, cancel, mode, creator, and expiry fields validate and round-trip identically',
        },
        {
          given: 'concurrent wake replacement, expiry boundary CO1-CO2, and provider/harness-specific cache keep-warm defaults with a per-entity override',
          expect: 'stale wakes expire cleanly without firing late and keep-warm wakes renew within the effective provider/entity cache window',
        },
      ],
      checks: ['R2'],
    }),
  ],
});
