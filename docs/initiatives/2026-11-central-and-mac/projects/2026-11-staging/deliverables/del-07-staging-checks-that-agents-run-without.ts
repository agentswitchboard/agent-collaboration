import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: 'DEL-07',
  title: 'Staging checks that agents run without the owner',
  destination: {
    page: 'index.html',
    fragment: 'DEL-07',
  },
  scope: {
    rules: ['R6', 'R9'],
    issues: [
      { id: 'configure-agent-owned-staging-account', title: 'Configure dedicated agent-owned staging account credentials in the agents vault per D11' },
      { id: 'verify-turnstile-and-automated-staging-checks', title: 'Test Turnstile compatibility first and prove agent-run staging sign-in and approval checks' },
    ],
    verificationChecks: ['V10'],
  },
  // 2026-12-07, M0/M1 Lead baaccc59: the D11 agent-owned staging person was resolved in the private record
  // (tmp/2026-12-02-staging-progress.md:5, P.3), and the a02 run matched it (D11 owner match, IL acceptance 3 Dec).
  // The second issue stays open: it is V10's proof.
  implementation: {
    closedIssues: ['configure-agent-owned-staging-account'],
    candidate: '578977504dc12c84deff5982542509facf4e8ff9',
    evidence: ['../../work-logs/2026-12-04-initiative-worklog.html#ver-staging-del03'],
  },
  verification: {
    build: '578977504dc12c84deff5982542509facf4e8ff9',
    outcomes: {
      V10: {
        kind: 'blocked',
        reason: "Recorded: case 1 (Turnstile off by DEL-09's option, confirmed live on a02; no CAPTCHA or anti-bot gate crossed on either pair; Google's automated-browser rejection stopped at once, with no bypass). Case 2 in part: agent sign-in on both pairs under each host's rpID with zero owner hot path, and on a02 a device login with refresh generation 1 to 2. Open: case 2's refresh on a03 (no receipt records it), and case 3. Reports state that the per-run secret was never echoed, but no recorded sweep of saved transcripts, logs and reports for vault secrets, authenticator seeds or private staging identifiers exists. v0.1.180-cutover-readiness.md also warns against capturing unredacted ps output.",
      },
    },
  },
});
