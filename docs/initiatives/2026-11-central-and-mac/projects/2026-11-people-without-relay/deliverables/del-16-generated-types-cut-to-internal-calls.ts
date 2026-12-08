import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-16",
  "title": "Delete generated signed-relay person types and align remaining generated types with D1",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-16"
  },
  "scope": {
    "rules": [
      "central-foundation/R7"
    ],
    "issues": [
      { "id": "list-every-generated-type-and-mark-internal-call-or-person-operation", "title": "Classify generated types into internal calls, signed-relay person types, and browser person WebSocket frames" },
      { "id": "remove-each-person-operation-type-when-its-call-is-on-the-persons-websocket", "title": "Unconditionally remove all signed-relay person intent/result types, JSON Schemas, and signature vectors once callers move" },
      { "id": "drift-test-covers-only-the-internal-calls", "title": "Keep or exclude browser person WebSocket types and scope the drift proof per owner decision D1" }
    ],
    "verificationChecks": [
      "central-foundation/V7"
    ]
  },
  "kind": "core"
});
