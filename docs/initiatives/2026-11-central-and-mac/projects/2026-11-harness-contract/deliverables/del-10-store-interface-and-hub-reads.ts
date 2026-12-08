import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-10",
  "title": "An interface for the store, and the event hub stops reading it",
  "destination": {
    "page": "moved-records.html",
    "fragment": "DEL-10"
  },
  "scope": {
    "rules": [
      "R14",
      "R28"
    ],
    "issues": [
      { "id": "store-contract-and-its-types-in-a-crate-neither-the-controller-nor-the-store-owns", "title": "Put store types and contract in a shared crate" },
      { "id": "store-crate-implements-the-store-contract", "title": "Store crate implements the store contract" },
      { "id": "event-hub-four-read-paths-answer-from-memory-only", "title": "Event hub four read paths answer from memory only" },
      { "id": "saved-and-live-joined-by-the-code-that-serves-each-read", "title": "Join saved and live data in each read path" },
      { "id": "build-refuses-the-event-hub-reaching-the-store", "title": "Build refuses the event hub reaching the store" }
    ],
    "verificationChecks": [
      "V1",
      "V2"
    ]
  },
  "kind": "core"
});
