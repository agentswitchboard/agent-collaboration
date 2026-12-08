import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-07",
  "title": "Central's wire types for TypeScript",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-07"
  },
  "scope": {
    "rules": [
      "R7"
    ],
    "issues": [
      { "id": "specta-export-behind-its-own-feature", "title": "Specta export behind its own feature" },
      { "id": "generated-file-with-drift-test", "title": "Generated file with drift test" },
      { "id": "three-schema-reshapes", "title": "Three schema reshapes" }
    ],
    "verificationChecks": [
      "V7"
    ]
  },
  "implementation": {
    "closedIssues": [
      "specta-export-behind-its-own-feature",
      "generated-file-with-drift-test",
      "three-schema-reshapes"
    ],
    "candidate": "ea77e7b9fa48c89a2addae097bbadfd71be369fb"
  },
  "kind": "core",
  "verification": {
    "build": "ea77e7b9fa48c89a2addae097bbadfd71be369fb",
    "outcomes": {
      "V7": {
        "kind": "passed",
        "observation": "The Verifier's own runs, twice, at 58f9fa556 and then at 30488b99e after the one review's six corrections: every case of the check; the generated TypeScript reproduced byte for byte from the Rust types; a changed field, a changed optionality, a relaxed closed type, an emptied fixture and a negative that stops failing each fail a check; a renamed required test fails the CI gate; the signed-intent vector's digest matches central's and an independent hash; nothing of the export in any production build or dependency graph. The accepted commit ea77e7b9f adds, on top of 30488b99e, merges of main and the registration of the two workspace-list types (123 declarations): the Lead compared the unit before and after and it is the same 89 files plus about 90 lines for the two types; the builder's command table and totals at that head (1,155 against 1,153 on main) were not rerun by the Verifier.",
        "evidence": "index.html#DEL-07"
      }
    }
  }
});
