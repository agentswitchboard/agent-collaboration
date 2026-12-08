import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-18",
  "title": "A command-line client for a person, with its own login",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-18"
  },
  "scope": {
    "rules": [
      "R5"
    ],
    "issues": [
      { "id": "login-with-its-own-keychain-item", "title": "Store the client login in its own keychain item" },
      { "id": "workspace-list-over-the-person-link", "title": "List workspaces over the person link" },
      { "id": "approvals-list-read-and-decide-over-the-person-link", "title": "List, read, and decide approvals over the person link" },
      { "id": "sign-in-admits-the-command-line-login-and-issues-the-approval-permission", "title": "Issue approval permission for command-line sign-in" },
      { "id": "proven-on-staging", "title": "Verify the journey on staging" }
    ],
    "verificationChecks": [
      "V4"
    ]
  },
  // 2026-12-07, M0/M1 Lead baaccc59: candidate moved from 6f6e1684 (#446, person approvals in the CLI) to
  // eea376f60 (#481, the direct /ws/cli client), which contains it (git merge-base --is-ancestor). The piece-3
  // recheck ended READY at Ruling 15 (switchboard fd3cda85, review-people-piece-3-code-recheck.md:27-29), so the
  // sign-in issue stays closed. proven-on-staging stays open.
  "implementation": {
    "closedIssues": [
      "login-with-its-own-keychain-item",
      "workspace-list-over-the-person-link",
      "approvals-list-read-and-decide-over-the-person-link",
      "sign-in-admits-the-command-line-login-and-issues-the-approval-permission"
    ],
    "candidate": "eea376f60257b2b082a6541443c7606b12cc4148",
    "evidence": [
      "../../evidence/2026-11-25-reading-and-checks/review-people-piece-1-code.md",
      "plans/2026-11-25-piece-1-approvals-from-the-cli.md",
      "plans/2026-11-25-piece-1-review.md",
      "plans/2026-11-25-piece-3-sign-in-admits-the-login-and-issues-the-permission.md",
      "../../evidence/2026-11-25-reading-and-checks/review-people-piece-3-code.md",
      "../../evidence/2026-11-25-reading-and-checks/review-people-piece-3-code-recheck.md"
    ]
  },
  "verification": {
    "build": "959fac3cd3fdefa19b5017887bc2b5e238193a24",
    "outcomes": {
      "V4": {
        "kind": "blocked",
        "reason": "Recorded on DEL-19 V4: direct person WebSocket admission and its refusals on Tokio and workerd (main CI 47682116121). Open for this client: replay and non-member refusals on the CLI route (shown on the Web route only), and a CLI login, workspace list and approval decide run against staging (issue proven-on-staging)."
      }
    }
  },
  "kind": "core"
});
