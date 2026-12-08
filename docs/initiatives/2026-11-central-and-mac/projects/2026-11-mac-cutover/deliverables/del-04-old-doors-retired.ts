import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-04",
  "title": "The old client interfaces and the Tailscale exposure removed",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-04"
  },
  "scope": {
    "rules": [
      "R10",
      "R12",
      "R29"
    ],
    "issues": [
      { "id": "app-server-pass-through-removed", "title": "App server pass through removed" },
      { "id": "acp-door-and-acp-command-removed", "title": "Remove the Router's ACP interface and the ACP command" },
      { "id": "app-server-shaped-door-and-native-command-removed", "title": "Remove the Router's app-server-shaped interface and native command" },
      { "id": "tailscale-exposure-removed", "title": "Tailscale exposure removed" },
      { "id": "collaboration-runtime-crate-removed", "title": "Collaboration runtime crate removed" }
    ],
    "verificationChecks": [
      "harness-contract/V1",
      "harness-contract/V4"
    ]
  },
  "kind": "core"
});
