import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-09",
  "title": "Sign-in's staging-only Turnstile-off option",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-09"
  },
  "scope": {
    "rules": [
      "R10"
    ],
    "issues": [
      { "id": "staging-host-predicate-and-schema", "title": "Add the Turnstile-off kind and the staging host predicate, refused at parse on every other issuer" },
      { "id": "server-captcha-off-branch", "title": "Build the provider without captcha plugins when Turnstile is off, keeping the silent logger and today's missing-secret behavior" },
      { "id": "sign-in-page-off-branch", "title": "Carry the Turnstile mode to the sign-in page: no bootstrap, no challenge CSP, social and passkey starts without a token" }
    ],
    "verificationChecks": [
      "V11"
    ]
  },
  "implementation": {
    "closedIssues": [
      "staging-host-predicate-and-schema",
      "server-captcha-off-branch",
      "sign-in-page-off-branch"
    ],
    "candidate": "2852164aa9d5648433c9dc06d1e736938e15e26b",
    "evidence": [
      "plans/2026-12-02-del-09-staging-turnstile-off.html#receipt-del-09"
    ]
  },
  // 2026-12-07, M0/M1 Lead baaccc59: build aligned with the acceptance. The Verifier re-ran on head 2852164a after
  // the CI fix: the test file 15/15 on Cloudflare and 1/1 on Node, host E2E 27/27, Chromium 16/16
  // (tmp/2026-12-02-del09-lead-acceptance.md:70-82). c4159484 was the pre-fix review build.
  "verification": {
    "build": "2852164aa9d5648433c9dc06d1e736938e15e26b",
    "outcomes": {
      "V11": {
        "kind": "passed",
        "observation": "With Turnstile off, the configuration parses only on exact loopback, *.workers.dev and two-label *.ts.net issuers, and is refused on custom domains, look-alikes, trailing dots, userinfo and generated non-staging hosts. On both the Worker and the Node host, social and passkey sign-in starts succeed without a token when it is off and are refused without one when it is deployed. With it off, the sign-in page loads no widget and names no challenge origin, and a real browser reaches the provider and completes a passkey sign-in. Production-shaped configurations are refused.",
        "evidence": "plans/2026-12-02-del-09-staging-turnstile-off.html#receipt-del-09"
      }
    }
  },
  "kind": "core"
});
