import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-06",
  "title": "Sign-in staging, Cloudflare pair, at the Cloudflare staging address",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-06"
  },
  "scope": {
    "rules": [
      "R6",
      "R7",
      "R9"
    ],
    "issues": [
      { "id": "deploy-main-to-auth-staging-host", "title": "Deploy main to the authentication staging host" },
      { "id": "pin-staging-passkey-rpid", "title": "Pin the staging passkey RP ID" },
      { "id": "bind-central-private-worker", "title": "Bind the private Central Worker" },
      { "id": "turnstile-hostname", "title": "Configure the Turnstile hostname" }
    ],
    "verificationChecks": [
      "V9"
    ]
  },
  "implementation": {
    "closedIssues": [
      "deploy-main-to-auth-staging-host",
      "pin-staging-passkey-rpid",
      "bind-central-private-worker",
      "turnstile-hostname"
    ],
    "candidate": "d46a7bc37e195a9d7c22e2743c15459249bc4ae2",
    "evidence": [
      "index.html#receipt-a03-p1"
    ]
  },
  // 2026-12-07, M0/M1 Lead baaccc59: d46a7bc37 is switchboard PR #36's merge; the a03 V9 run was at 57897750,
  // which contains it (gh compare: ahead 7, behind 0).
  "verification": {
    "build": "578977504dc12c84deff5982542509facf4e8ff9",
    "outcomes": {
      "V9": {
        "kind": "blocked",
        "reason": "Recorded on a03 at 57897750 (Initiative Lead acceptance, 3 Dec), without Google and without the Tokio pair: case 1 (CTAP2 passkey registration, then a clear-state fresh sign-in under the host's own rpID) and case 3 (wrong-rpID refusal). The guarded Worker deploy preserved all bindings and siblings. Case 2 in part (a03-p1): device logins approved and two Macs 'enrolled, connected'. Open: case 2's first refresh. No receipt records a machine-token refresh on the Cloudflare pair."
      }
    }
  },
  "kind": "core"
});
