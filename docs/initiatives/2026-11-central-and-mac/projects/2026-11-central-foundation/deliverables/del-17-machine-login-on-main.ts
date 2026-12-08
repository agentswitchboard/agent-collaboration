import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-17",
  "title": "Machine login on Switchboard main, both hosts",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-17"
  },
  "scope": {
    "rules": [
      "R15",
      "R16"
    ],
    "issues": [
      { "id": "merge-b3-sign-in-carrier-onto-main", "title": "Merge the B3 sign-in carrier onto main" },
      { "id": "device-approval-page-with-request-conflict", "title": "Handle request conflicts on the device approval page" },
      { "id": "link-carrier-on-both-hosts", "title": "Run the link carrier on both hosts" }
    ],
    "verificationChecks": [
      "V15"
    ]
  },
  "implementation": {
    "closedIssues": [
      "merge-b3-sign-in-carrier-onto-main",
      "device-approval-page-with-request-conflict",
      "link-carrier-on-both-hosts"
    ],
    "candidate": "33e445dbb5351ca94fb94bb2da24bb8f4116aaa3"
  },
  "kind": "core",
  "verification": {
    "build": "33e445dbb5351ca94fb94bb2da24bb8f4116aaa3",
    "outcomes": {
      "V15": {
        "kind": "passed",
        "observation": "Switchboard PR #13, squash-merged as main 33e445db from head 3948b23e. It is pinned to central main 773ad8fb (machine login). Against REAL central on both pairings (Tokio native and the Workerd private build): device approval with paged ListWorkspaces (101 workspaces); the replay sequence 200, then 409 requestConflict on a changed selection, then 200 for the same selection, with the Switchboard row and central's change ledger unchanged; the link welcome deadline; and the revoked 4101 close. The Node host has no central socket address beyond its configured one. The decision claim's release rule cites central's stored_approval_resolves_after_approver_loses_permission (Tokio and Workerd). Seven review closure checks are closed, and three red-before-fix rounds caught every rule. CI 45129628266 at 3948b23e succeeded with 894 host tests. Real-central witnesses are local receipts, since CI carries no central artifacts. Not observed: browser click-through, and a joined sign-in-issued machine credential admitted on a central link; both are staging.",
        "evidence": "index.html#DEL-17"
      }
    }
  }
});
