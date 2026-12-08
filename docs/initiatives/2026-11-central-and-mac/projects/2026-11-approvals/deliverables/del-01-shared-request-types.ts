import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-01",
  "title": "The shared request types",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-01"
  },
  "scope": {
    "rules": [
      "R4",
      "R13",
      "R17",
      "R20"
    ],
    "issues": [
      { "id": "approval-request-protocol-crate", "title": "Create the approval request protocol crate" },
      { "id": "checked-ids-in-workspace-ids", "title": "Use checked IDs for workspace IDs" },
      { "id": "wire-roots-listed-by-hand-and-typescript-export", "title": "List wire roots manually and export TypeScript types" }
    ],
    "verificationChecks": [
      "V1"
    ]
  },
  "implementation": {
    "closedIssues": [
      "approval-request-protocol-crate",
      "checked-ids-in-workspace-ids",
      "wire-roots-listed-by-hand-and-typescript-export"
    ],
    "candidate": "6a9ca7b56f8e3ddbcc662afcb9ff530994521664"
  },
  "kind": "core",
  "verification": {
    "build": "6a9ca7b56f8e3ddbcc662afcb9ff530994521664",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "Two full reviews (nine findings, then ten) and one follow-up from the machine's review, each with decoded inputs, all applied; the second reviewer's own runs: 44 of 44 native with the TypeScript export byte-identical, both wasm32 checks, the digest vectors equal to central's on six specimens. At the final head 6a9ca7b56 the builder's table: 50 and 51 protocol tests by feature, 68 architecture tests, 511 fleet and central caller tests, 408 Tokio tests, four Worker builds. The Lead read the type inventory, the six RPC bindings, the absence of any later-component type and of any default arm in the protocol helpers. The crate is the core: six typed calls and two request kinds.",
        "evidence": "index.html#DEL-01"
      }
    }
  }
});
