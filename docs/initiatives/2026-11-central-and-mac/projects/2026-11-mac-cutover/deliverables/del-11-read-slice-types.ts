import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-11",
  "title": "The read slice: inspect, load and watch a session through types-only crates",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-11"
  },
  "scope": {
    "rules": [
      "R43"
    ],
    "issues": [
      { "id": "private-cut-operation-id-load-requests-and-positions-with-their-proof", "title": "Prove private load requests and positions with operation IDs" },
      { "id": "held-decisions-made-turn-item-and-call-ids-load-answers-watch-end-and-paging", "title": "Add IDs to decisions, turns, items, and calls; page reads" },
      { "id": "inspect-request-and-result-ready-saved-not-loaded-or-unavailable", "title": "Inspect request and result ready saved not loaded or unavailable" },
      { "id": "load-as-its-own-admitted-request-with-a-caller-held-operation-id", "title": "Admit load requests with caller-held operation IDs" },
      { "id": "watch-request-records-positions-and-end-as-closed-types", "title": "Watch request records positions and end as closed types" },
      { "id": "schema-and-serialized-examples-published-from-the-rust-types", "title": "Schema and serialized examples published from the Rust types" },
      { "id": "three-crates-in-the-dependency-comparison-with-an-isolated-consumer-build", "title": "Compare three crates with an isolated consumer build" }
    ],
    "verificationChecks": [
      "V12"
    ]
  },
  "implementation": {
    "closedIssues": [
      "private-cut-operation-id-load-requests-and-positions-with-their-proof"
    ],
    "candidate": "01a62c9b326a61f1e63841fbb6a1d792e3f0d6ff"
  },
  "kind": "core"
});
