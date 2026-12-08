import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-08",
  "title": "Start the self-hosted pair on any Mac with one command",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-08"
  },
  "scope": {
    "rules": [
      "R5"
    ],
    "issues": [
      { "id": "pair-settings-from-machine-name", "title": "Derive both services' settings from the machine's tailnet name" },
      { "id": "isolated-service-lifecycle", "title": "Start and stop only the pair's own services" },
      { "id": "own-https-mappings-only", "title": "Claim and release only the pair's own HTTPS mappings" },
      { "id": "read-only-status-and-health", "title": "Report status and health without changing anything" },
      { "id": "runbook-and-key-fetch-path", "title": "One runbook, with a key-fetch path that works behind the proxy" },
      { "id": "second-mac-proof-of-the-command", "title": "Prove the command on a second Mac with the production Router untouched" }
    ],
    "verificationChecks": [
      "V5"
    ]
  },
  "implementation": {
    "closedIssues": [
      "pair-settings-from-machine-name",
      "isolated-service-lifecycle",
      "own-https-mappings-only",
      "read-only-status-and-health",
      "runbook-and-key-fetch-path",
      "second-mac-proof-of-the-command"
    ],
    "candidate": "64d62af135907e3b4ac9450e3774508f16c100f5",
    "evidence": [
      "plans/2026-12-02-del-08-self-hosted-pair-one-command.html#receipt-del-08"
    ]
  },
  "verification": {
    "build": "64d62af135907e3b4ac9450e3774508f16c100f5",
    "outcomes": {
      "V5": {
        "kind": "passed",
        "observation": "On the first Mac, one command set up, started, checked, restarted by label and stopped the Node sign-in host and Tokio central behind tailnet HTTPS. Each verb repeated changes nothing. Ctrl-C releases the HTTPS mappings, then stops sign-in, then central. A root inside the Router's folder, a held local port, a foreign HTTPS mapping, a loopback machine name and a dangling symlink are each refused with nothing created. The production Router's processes, start times, listeners and folders were identical before and after, and the health check passed against the second Mac's live staging pair.",
        "evidence": "plans/2026-12-02-del-08-self-hosted-pair-one-command.html#receipt-del-08"
      }
    }
  },
  "kind": "core"
});
