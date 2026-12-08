import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-10",
  "title": "The new allowance record on the wire, ahead of what writes it",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-10"
  },
  "scope": {
    "rules": [
      "R7"
    ],
    "issues": [
      { "id": "machine-allowance-changed-as-a-wire-type", "title": "Add machine allowance as a wire type" },
      { "id": "generated-header-names-read-only-signed-roots", "title": "Generate header names from signed roots only" }
    ],
    "verificationChecks": [
      "V7"
    ]
  },
  "implementation": {
    "closedIssues": [
      "machine-allowance-changed-as-a-wire-type",
      "generated-header-names-read-only-signed-roots"
    ],
    "candidate": "cdbd0564d216a949d44e4f7c360a9c9be70f323f"
  },
  "kind": "core",
  "verification": {
    "build": "cdbd0564d216a949d44e4f7c360a9c9be70f323f",
    "outcomes": {
      "V7": {
        "kind": "passed",
        "observation": "The Verifier's own runs. The new record round-trips as exactly decision D7's bytes in both states; a missing field, an unknown field or state, a target id on the new kind and the new kind on an old-shaped record are each refused by the Rust type and the schema; all seven existing kinds round-trip byte for byte. A real signed change-records reply on both hosts is byte-identical to main's (1,868 bytes, same hash): nothing central produces today changed. The generated TypeScript is reproduced byte for byte, the eight exact tests pass, and renaming a field without regenerating fails. Nothing of the export in a production build. Format, workspace Clippy and the locked test compile exit 0; the two touched crates pass the same tests as main.",
        "evidence": "index.html#DEL-10"
      }
    }
  }
});
