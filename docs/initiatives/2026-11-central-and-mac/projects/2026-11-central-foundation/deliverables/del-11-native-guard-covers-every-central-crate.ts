import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-11",
  "title": "The no-test-code check covers every central crate and the running program",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-11"
  },
  "scope": {
    "rules": [
      "R10"
    ],
    "issues": [
      { "id": "covered-crates-derived-from-the-dependency-graph", "title": "Derive covered crates from the dependency graph" },
      { "id": "the-running-program-is-scanned", "title": "Scan the running program" }
    ],
    "verificationChecks": [
      "V10"
    ]
  },
  "implementation": {
    "closedIssues": [
      "covered-crates-derived-from-the-dependency-graph",
      "the-running-program-is-scanned"
    ],
    "candidate": "a0eddf519dffa3a074d1bd6ddff296785bfcb46a"
  },
  "kind": "core",
  "verification": {
    "build": "a0eddf519dffa3a074d1bd6ddff296785bfcb46a",
    "outcomes": {
      "V10": {
        "kind": "passed",
        "observation": "The Verifier's own runs on Apple Silicon. The check built and scanned 61 workspace archives and the shipping program; a scratch crate added as a real dependency raised that to 62 with no edit to the check. Real builds with test support and with a fixture marker, a missing build record and a foreign executable each failed with the intended message. The scanned executable was the process image of a real central serve start and stop. The pipeline step runs the check as its only command. Not observed: the hosted Linux job, until the pull request runs.",
        "evidence": "index.html#DEL-11"
      }
    }
  }
});
