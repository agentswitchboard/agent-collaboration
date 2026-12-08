import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-02',
  title: 'Central-to-Mac wake delivery offer, all 11 S4a ops (d5-d10), jiff 1, CO1-CO2, and cache keep-warm',
  destination: {
    page: 'index.html',
    fragment: 'DEL-02',
  },
  scope: {
    needs: ['N1'],
    rules: ['R2'],
    designItems: ['M2'],
    issues: [
      { id: 'central-to-mac-wake-offer-frame', title: 'Extend Central mail query and link delivery validation to offer fired wakes dynamically via portable central_session_id -> current host attachment (surviving AuthorizeSessionReattachmentRpc + ReattachSessionRpc per initiative/D111)' },
      { id: 'eleven-s4a-wake-ops-and-jiff-1', title: 'Implement all 11 S4a wake operations (d5 through d10) with jiff 1 time rules' },
      { id: 'co1-co2-and-cache-keep-warm', title: 'Enforce CO1-CO2 wake invariants and implement cache keep-warm support' },
      { id: 'staging-cross-mac-wake-journey', title: 'Verify M2 Goal #1 real-session cross-Mac wake firing and delivery across Claude, Cursor, and Antigravity ACP with Hop 1 per-session MCP proof and Central-authenticated create_admitted() intake on fresh a02 (Tokio) + a03 (Cloudflare) staging before prod cutover and v0.1.180 (initiative/D113)' },
    ],
    verificationChecks: ['V2'],
  },
  implementation: {
    closedIssues: [
      'central-to-mac-wake-offer-frame',
      'eleven-s4a-wake-ops-and-jiff-1',
      'co1-co2-and-cache-keep-warm',
      'staging-cross-mac-wake-journey',
    ],
    candidate: '6766fecb1dd175a9979401e2e862b313edbb6122',
    evidence: [
      '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23c9e-a62a-7033-85ab-24250fe1df91',
      '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23fca-2690-7e90-958b-acc59d871c3c',
      '../2026-11-staging/v0.1.180-cutover-readiness.md',
    ],
  },
  verification: {
    build: '6766fecb1dd175a9979401e2e862b313edbb6122',
    outcomes: {
      V2: {
        kind: 'passed',
        observation: 'Verified on PR #522 (6766fecb1, v0.1.180, after PR #517 72feebfa5 D99): all 11 S4a wake ops, jiff 1 time rules, CO1-CO2 invariants, Central keep-warm, and real cross-Mac wake firing/delivery pass on staging.',
        evidence: '../../work-logs/2026-12-04-initiative-worklog-full-account.html#entry-01a23fca-2690-7e90-958b-acc59d871c3c',
      },
    },
  },
});
