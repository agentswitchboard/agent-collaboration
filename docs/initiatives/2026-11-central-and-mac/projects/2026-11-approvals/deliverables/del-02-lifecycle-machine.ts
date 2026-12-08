import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-02",
  "title": "The lifecycle machine",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-02"
  },
  "scope": {
    "rules": [
      "R2",
      "R3",
      "R5",
      "R7",
      "R8",
      "R12"
    ],
    "issues": [
      { "id": "fleet-approvals-crate-with-the-pure-machine", "title": "Create the Fleet approvals crate with its pure machine" },
      { "id": "model-test-against-a-separate-description", "title": "Test the model against a separate description" }
    ],
    "verificationChecks": [
      "V2"
    ]
  },
  "implementation": {
    "closedIssues": [
      "fleet-approvals-crate-with-the-pure-machine",
      "model-test-against-a-separate-description"
    ],
    "candidate": "213f693151f3a101dc5a5a8d863e11417acdc029"
  },
  "kind": "core",
  "verification": {
    "build": "213f693151f3a101dc5a5a8d863e11417acdc029",
    "outcomes": {
      "V2": {
        "kind": "passed",
        "observation": "One full review of the core machine (findings applied in one pass) and one Verifier observation at <code>213f69315</code> from a frozen archive with its own probes: recipient binding, the clock witness, first raise, replay and ending, parent and enrollment end, and an independently written edge matrix. One finding stayed open by design at this unit's edge: the machine checks that the supplied route's members are the ones deciding, and cannot itself prove where the route came from. That proof is the store's (DEL-03), which derives the route from session records inside the applying write. The Lead read the transition table against the protocol model's central table and the absence of storage, clocks and panics in the reducer.",
        "evidence": "index.html#DEL-02"
      }
    }
  }
});
