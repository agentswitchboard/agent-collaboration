import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-14",
  "title": "D · Join and prove: sessions through central, on the Mac",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-14"
  },
  "scope": {
    "rules": [
      "R46"
    ],
    "issues": [
      { "id": "join-a-b-and-c", "title": "Join A, B, and C" },
      { "id": "first-message-on-staging-per-harness", "title": "Send the first message on staging for each harness" }
    ],
    "verificationChecks": [
      "V14"
    ]
  },
  "kind": "core"
});
