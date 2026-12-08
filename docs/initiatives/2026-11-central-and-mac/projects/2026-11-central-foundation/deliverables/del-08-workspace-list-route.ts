import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-08",
  "title": "The workspace list for sign-in's approval picker",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-08"
  },
  "scope": {
    "rules": [
      "R1",
      "R8"
    ],
    "issues": [
      { "id": "list-workspaces-owner-route", "title": "List workspaces owner route" },
      { "id": "checked-list-statement-with-typed-row", "title": "Checked list statement with typed row" },
      { "id": "both-hosts-serve-it-privately", "title": "Both hosts serve it privately" }
    ],
    "verificationChecks": [
      "V1",
      "V8"
    ]
  },
  "implementation": {
    "closedIssues": [
      "list-workspaces-owner-route",
      "checked-list-statement-with-typed-row",
      "both-hosts-serve-it-privately"
    ],
    "candidate": "d788c13f4fb9be7d33e9b46c0eeed5d3589792a0"
  },
  "kind": "core",
  "verification": {
    "build": "d788c13f4fb9be7d33e9b46c0eeed5d3589792a0",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "The page statement is one literal SQL file, compile-time checked into a private typed row against the migrated schema. The builder ran the repository's preparation check, exit 0, and holds a compile error from a deliberately mismatched column type reaching that check; the Verifier read the statement and its witness and did not rerun the preparation check. The rename-fails behaviour of the mechanism itself was observed for DEL-01.",
        "evidence": "index.html#DEL-08"
      },
      "V8": {
        "kind": "passed",
        "observation": "The Verifier's own runs on Tokio and Workerd storage: none, one and several workspaces including an archived one; a walk over more than one page with a workspace created between pages; no permission; another organization; an unknown stored state rejected. The signed request's own statement read 101 rows for a page of 100 and 2 for a late page of one, and widening only the route's fetch failed that bound. Removing the organization check and the permission check each failed its named test on both hosts. The reply type and its schema reject 101 rows and a missing continuation; a new route without a second-factor classification does not compile. Whole packages, no filter: native 511 to 514, Workerd 354 to 357.",
        "evidence": "index.html#DEL-08"
      }
    }
  }
});
