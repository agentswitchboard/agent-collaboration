import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-04",
  "title": "K3 · Receiving: the inbox and the hand-over to a session",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-04"
  },
  "scope": {
    "rules": [
      "R15",
      "R16",
      "R17",
      "R18",
      "R19",
      "R20"
    ],
    "issues": [
      { "id": "keep-durably-then-acknowledge", "title": "Keep durably then acknowledge" },
      { "id": "only-two-answers", "title": "Only two answers" },
      { "id": "exactly-once-to-the-agent", "title": "Exactly once to the agent" },
      { "id": "hand-over-at-most-once-a-minute", "title": "Hand over at most once a minute" },
      { "id": "held-for-a-session-not-running", "title": "Held for a session not running" },
      { "id": "reoffer-only-on-reconnect", "title": "Reoffer only on reconnect" }
    ],
    "verificationChecks": [
      "V4"
    ]
  },
  "implementation": {
    "closedIssues": [
      "keep-durably-then-acknowledge",
      "only-two-answers",
      "exactly-once-to-the-agent",
      "hand-over-at-most-once-a-minute",
      "held-for-a-session-not-running",
      "reoffer-only-on-reconnect"
    ],
    "candidate": "a3d2c3215f70185f12084946ee98ada917326695"
  },
  "kind": "core"
});
