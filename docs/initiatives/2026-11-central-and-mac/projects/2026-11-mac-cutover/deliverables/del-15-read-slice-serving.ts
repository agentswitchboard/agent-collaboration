import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-15",
  "title": "The read slice serving: serve inspect, load and watch on /mcp/session after M2 admission",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-15"
  },
  "scope": {
    "rules": [
      "R43"
    ],
    "issues": [
      { "id": "session-endpoint-serves-the-new-shapes-and-refuses-the-three-part-form", "title": "Serve new session shapes on /mcp/session under M2 admission; refuse the three-part form everywhere (proved via direct admitted /mcp/session caller; live TUI + daemon journey runs in daemon-gateway-tui/DEL-02)" }
    ],
    "verificationChecks": [
      "V10"
    ]
  },
  "kind": "core"
});
