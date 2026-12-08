import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-19",
  "title": "Codex · The same lifecycle: launch, first message, then single D57 register",
  "destination": {
    "page": "../2026-11-mac-side/index.html",
    "fragment": "DEL-19"
  },
  "scope": {
    "designItems": [
      "M1"
    ],
    "rules": [
      "R46"
    ],
    "issues": [
      { "id": "codex-start-first-message-then-bind", "title": "Launch Codex, send its first message, then register with Central in one D57 call" },
      { "id": "tool-address-per-codex-thread", "title": "Use one tool address per Codex thread" },
      { "id": "minute-notice-for-codex", "title": "Send Codex a notice every minute" }
    ],
    "verificationChecks": [
      "V14"
    ]
  },
  "kind": "core"
});
