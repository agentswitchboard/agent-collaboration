import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-03",
  "title": "Machine login, with the typed close code",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-03"
  },
  "scope": {
    "rules": [
      "R1",
      "R2",
      "R4"
    ],
    "issues": [
      { "id": "fleet-machine-login-crate", "title": "Fleet machine login crate" },
      { "id": "typed-close-code", "title": "Add a typed close code" },
      { "id": "request-conflict-answer", "title": "Return a request conflict answer" },
      { "id": "remove-unused-client-disable-messages", "title": "Remove unused client-disable messages" }
    ],
    "verificationChecks": [
      "V1",
      "V2",
      "V4"
    ]
  },
  "implementation": {
    "closedIssues": [
      "fleet-machine-login-crate",
      "typed-close-code",
      "request-conflict-answer",
      "remove-unused-client-disable-messages"
    ],
    "candidate": "c6d8efdd9b43ddb6303c2cb0c873412903d07e44"
  },
  "kind": "core",
  "verification": {
    "build": "c6d8efdd9b43ddb6303c2cb0c873412903d07e44",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "The Verifier ran the repository's SQLx preparation against the migrated inputs at 8cc67a223: exit 0, all 152 metadata hashes identical. Removing the workspace-access witness made preparation exit 1; renaming the projected column made the owning witness fail to compile. Its audit of the seven machine-login guard statements and two proof-floor guards found no primary key on the left of an assignment. The builder's table on the merged head c6d8efdd9 repeats the SQLx metadata check.",
        "evidence": "index.html#DEL-03"
      },
      "V2": {
        "kind": "passed",
        "observation": "At 8cc67a223 the Verifier ran the pure and host model properties on both hosts (generated inputs, seed 20261122) and six whole-suite removals. Four failed their tests on both hosts. Removing the generation relation survived the Workerd suite; a permanent Workerd test was added and the builder's control shows it failing under that removal (its log read by the Lead). The Verifier's own whole-suite Workerd mutation runs at 5100eac70 did not finish; that limit is recorded on the pull request.",
        "evidence": "index.html#DEL-03"
      },
      "V4": {
        "kind": "passed",
        "observation": "Central's half, observed by the Verifier's own socket probes at 5100eac70 on Tokio and Workerd: twelve scenarios per host across frame entry and the later applying check. A still-enrolled machine whose link lapsed gets the retryable reply and close 4102; an owner-ended or idle-ended enrollment gets the final refusal and 4101 or 4103; every reply correlated, zero writes. Whole suites 793 native and 408 Workerd; 809 and 408 on the merged head. That a Mac does not redial after a final close is the Mac's link driver (mac-side DEL-13), which does not exist yet.",
        "evidence": "index.html#DEL-03"
      }
    }
  }
});
