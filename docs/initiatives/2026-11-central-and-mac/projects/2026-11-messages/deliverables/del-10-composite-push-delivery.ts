import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-10',
  title: '3-way composite push-delivery (Managed ACP -> Codex app-server -> Claude Code peer)',
  destination: { page: 'index.html', fragment: 'DEL-10' },
  scope: {
    needs: ['U8'],
    rules: ['R15', 'R17', 'R18', 'R19'],
    issues: [
      {
        id: 'composite-push-delivery-chain',
        title: 'Route inbox push-delivery across Managed ACP, Codex app-server, and Claude Code peer writers in priority order with fail-closed CannotSteer and exact session attribution',
      },
    ],
    verificationChecks: ['V4'],
  },
  implementation: {
    closedIssues: ['composite-push-delivery-chain'],
    candidate: 'ff693f525d2092f947f87f75b1de88024610227e',
    // PR #531 merged 2026-12-07T12:19:56Z (merge commit ff693f525d2092f947f87f75b1de88024610227e, head d0dbb48d1, v0.1.184, 100% CI Gate GREEN).
    // Sidekick provenance: Lead antigravity-local/b3e98084 (Gemini), Implementer claude-local/9b9ecdbe (Claude Opus), Verifier codex-local/01a2502d (OpenAI gpt-6.2-sol high), Fresh Reviewer codex-local/01a25036 (OpenAI gpt-6.2-sol high).
    evidence: [
      '../../evidence/2026-12-07-del10/del10-lead-acceptance.md',
      '../../evidence/2026-12-07-del10/del10-verifier-report.md',
      '../../evidence/2026-12-07-del10/del10-reviewer-report.md',
      '../../evidence/2026-12-07-del10/del10-sensitivity-receipts.md',
    ],
  },
  verification: {
    build: 'ff693f525d2092f947f87f75b1de88024610227e',
    outcomes: {
      V4: {
        kind: 'passed',
        observation: 'Verified at head d0dbb48d1 (merged ff693f525, PR #531, 100% CI Gate GREEN): Independent Sol Verifier 01a2502d VERIFIED, Fresh Sol Reviewer 01a25036 APPROVED (review-checks.ts 13/13 cleared), 55/55 delivery + 40/40 collaboration_runtime tests PASS, including real live managed ACP Busy/Cancelling overlap and RecordingClaudePeerWriter destination session_id assertion.',
        evidence: '../../evidence/2026-12-07-del10/del10-verifier-report.md',
      },
    },
  },
});
