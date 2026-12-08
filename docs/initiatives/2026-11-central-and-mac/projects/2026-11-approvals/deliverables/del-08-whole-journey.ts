import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-08",
  "title": "The whole system accepted, on each host",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-08"
  },
  "scope": {
    "rules": [
      "R7",
      "R8",
      "R11",
      "R12",
      "R14",
      "R18"
    ],
    "issues": [
      { "id": "assemble-the-candidate-in-acceptance-staging", "title": "Assemble the candidate in acceptance staging" },
      { "id": "run-the-journey-on-the-cloudflare-pair", "title": "Run the journey on the Cloudflare pair" },
      { "id": "run-the-journey-on-the-second-mac-pair", "title": "Run the journey on the second Mac pair" },
      { "id": "assert-the-doors-are-not-served-elsewhere", "title": "Assert the Router's interfaces are not served elsewhere" }
    ],
    "verificationChecks": [
      "V7"
    ]
  },
  "kind": "core"
});
