import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-03",
  "title": "One interface that does everything the old ones did",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-03"
  },
  "scope": {
    "rules": [
      "R9",
      "R11",
      "R13",
      "R33",
      "R34",
      "R37"
    ],
    "issues": [
      { "id": "door-calls-the-controller-through-its-interfaces", "title": "The Router's interface calls the controller through its interfaces" },
      { "id": "no-such-session-refusal", "title": "No such session refusal" },
      { "id": "claude-skills-and-commands-at-the-door", "title": "Expose Claude skills and commands at the Router's interface" },
      { "id": "folder-trust-and-effort-at-the-door", "title": "Check folder trust and effort at the Router's interface" }
    ],
    "verificationChecks": [
      "harness-contract/V2",
      "harness-contract/V3",
      "harness-contract/V4"
    ]
  },
  "kind": "core"
});
