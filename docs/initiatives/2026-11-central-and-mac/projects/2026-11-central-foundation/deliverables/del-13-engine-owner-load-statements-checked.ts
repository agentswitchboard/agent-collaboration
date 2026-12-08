import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-13",
  "title": "The engine's wake, schedule and mail-expiry statements are checked",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-13"
  },
  "scope": {
    "rules": [
      "R1"
    ],
    "issues": [
      { "id": "owner-load-and-transition-statements-checked", "title": "Check owner-load and transition statements" },
      { "id": "attempt-guard-expansions-checked", "title": "Check attempt guard expansions" }
    ],
    "verificationChecks": [
      "V1"
    ]
  },
  "implementation": {
    "closedIssues": [
      "owner-load-and-transition-statements-checked",
      "attempt-guard-expansions-checked"
    ],
    "candidate": "0371f19526eb8c5ff7c480bd0e659aff11b3b0e2"
  },
  "kind": "core",
  "verification": {
    "build": "0371f19526eb8c5ff7c480bd0e659aff11b3b0e2",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "The Verifier's own runs at 0371f1952 on Tokio and Workerd storage, after one review and one correction pass. The twelve statements match main's text and SQLx catalog and answer the same in a direct old-against-new matrix on both stores, including NULLs, stale guards and unknown stored values. The two review corrections hold: swapping two same-typed guard cells no longer compiles, and with each required comparison bypassed (the expiry reason; the prior-attempt existence check for wake, schedule and expiry) its race test fails on both hosts. Whole packages 519 to 526 native and 377 to 384 Workerd with main's tests all present; formatting, Clippy and the locked compile pass.",
        "evidence": "index.html#DEL-13"
      }
    }
  }
});
