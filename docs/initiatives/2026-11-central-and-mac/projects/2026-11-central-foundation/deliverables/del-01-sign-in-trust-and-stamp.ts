import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-01",
  "title": "Sign-in trust and the organization stamp",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-01"
  },
  "scope": {
    "rules": [
      "R1",
      "R2"
    ],
    "issues": [
      { "id": "fleet-signin-crate", "title": "Create the Fleet sign-in crate" },
      { "id": "checked-stamp-queries", "title": "Checked stamp queries" },
      { "id": "stamp-standing-issuer-machines", "title": "Stamp standing issuer machines" },
      { "id": "shared-types-to-contracts", "title": "Shared types to contracts" }
    ],
    "verificationChecks": [
      "V1",
      "V2"
    ]
  },
  "implementation": {
    "closedIssues": [
      "fleet-signin-crate",
      "checked-stamp-queries",
      "stamp-standing-issuer-machines",
      "shared-types-to-contracts"
    ],
    "candidate": "8711b304499a3ece455319816289433ab874aa1c"
  },
  "kind": "core",
  "verification": {
    "build": "8711b304499a3ece455319816289433ab874aa1c",
    "outcomes": {
      "V1": {
        "kind": "passed",
        "observation": "The Verifier's own runs. The full preparation check exits 0 and the checked metadata is byte-identical to the head. A column renamed in the migrated schema without its query fails the owning compile-time check. The new stamp and audit writes use repository-owned SQL files and no statement text is built at runtime; two older inline audit reads moved unchanged and belong to the machine-login unit. Observed at 08416b9fa; the one later commit, f6482c334, changes names only (SQL, prepared-query records, schemas, fixtures and wire byte-identical; the Rust token streams equal after reversing the renames). Three commits follow, none changing the behaviour observed: a2a389366 builds the verifiers through one constructor in the core crate, so the Cloudflare crate compiles for the host target with test support on (the Verifier ran both workspace commands, exit 0); 63b03d400 adds one header to a test fixture's request and a workaround record (200 of 200 Linux runs pass, against 126 of 200 for its parent); 8711b3044 merges main's proxy test repair and touches nothing else.",
        "evidence": "index.html#DEL-01"
      },
      "V2": {
        "kind": "passed",
        "observation": "The Verifier's own runs. The three generated lifecycles (stamp, cached standing, issuer keys) pass against their separately written descriptions on Tokio storage and on Workerd storage at a recorded seed, 64 cases each. Removing one rule from each machine fails exactly its named permanent test on both hosts, and so does the reviewer's old-stamp-state removal. Whole packages with no name filter: 683 native, 351 Tokio and 354 Workerd pass against main's 662, 343 and 347, with every main test matched by name or by a documented move. Counted at f6482c334; the builder's whole verification package at the final head passes 1,449 tests and the Workerd suite 34 of 34.",
        "evidence": "index.html#DEL-01"
      }
    }
  }
});
