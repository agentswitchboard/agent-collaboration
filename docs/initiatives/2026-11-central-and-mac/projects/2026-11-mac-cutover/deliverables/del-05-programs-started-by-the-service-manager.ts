import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-05",
  "title": "Two programs the service manager starts, and the Host as commands",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-05"
  },
  "scope": {
    "rules": [
      "R1",
      "R2",
      "R3",
      "R4",
      "R5",
      "R6",
      "R7",
      "R8",
      "R27",
      "R30"
    ],
    "issues": [
      { "id": "switchboard-router-program", "title": "Switchboard Router program" },
      { "id": "service-registration-interface-with-launchd", "title": "Service registration interface with launchd" },
      { "id": "install-status-and-upgrade-commands", "title": "Install status and upgrade commands" },
      { "id": "crash-returns-same-version", "title": "Crash returns same version" },
      { "id": "deliberate-stop-stays-stopped", "title": "Deliberate stop stays stopped" }
    ],
    "verificationChecks": [
      "harness-contract/V1",
      "harness-contract/V2",
      "harness-contract/V4"
    ]
  },
  "kind": "core"
});
