import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-06",
  "title": "The engine crate's names say what things do",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-06"
  },
  "scope": {
    "rules": [
      "R6"
    ],
    "issues": [
      { "id": "rename-modules-and-files", "title": "Rename modules and files" },
      { "id": "rename-public-names-and-callers", "title": "Rename public names and callers" },
      { "id": "rename-private-names", "title": "Rename private names" }
    ],
    "verificationChecks": [
      "V6"
    ]
  },
  "implementation": {
    "closedIssues": [
      "rename-modules-and-files",
      "rename-public-names-and-callers",
      "rename-private-names"
    ],
    "candidate": "0f128fae3c7364aecfb39514a9fb3a47f6259d5a"
  },
  "kind": "core",
  "verification": {
    "build": "0f128fae3c7364aecfb39514a9fb3a47f6259d5a",
    "outcomes": {
      "V6": {
        "kind": "passed",
        "observation": "SQL, prepared-query records, schemas and fixtures byte-identical to main; literals of the 44 changed Rust files equal except one test-file path and one error field name; test inventories match on both hosts; 662 native and 347 Workers-runtime tests pass on both; no ruled-out name in the crate. Production Wasm differs only by moved source paths in panic-location data and the address shifts that follow. The Verifier marked it open on an expectation of mine that was too narrow; accepted by the Lead as a pure rename.",
        "evidence": "index.html#DEL-06"
      }
    }
  }
});
