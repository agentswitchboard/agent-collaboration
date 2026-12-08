import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-04",
  "title": "K4 · One link driver, admitted and renewed",
  "destination": {
    "page": "moved-records.html",
    "fragment": "DEL-04"
  },
  "scope": {
    "rules": [
      "R21",
      "R22",
      "R23"
    ],
    "issues": [
      { "id": "one-link-driver-in-the-host", "title": "One link driver in the host" },
      { "id": "token-renewed-on-the-open-connection", "title": "Token renewed on the open connection" },
      { "id": "reconnect-without-an-operator", "title": "Reconnect without an operator" }
    ],
    "verificationChecks": [
      "V4"
    ]
  },
  "implementation": {
    "closedIssues": [
      "one-link-driver-in-the-host",
      "token-renewed-on-the-open-connection",
      "reconnect-without-an-operator"
    ],
    "candidate": "80a012e8d77a3c73e6de502d08ba61179fe87bd7",
    "evidence": [
      "../../work-logs/worklog-2026-11-28.html#link-calls-PR476"
    ]
  },
  "kind": "core",
  "verification": {
    "build": "80a012e8d77a3c73e6de502d08ba61179fe87bd7",
    "outcomes": {
      "V4": {
        "kind": "passed",
        "observation": "The Verifier's own runs at 80a012e8d on native central, each case shown failing on a wrong build of the Verifier's choosing and restored. R21: forged and misbound credentials and a revoked machine are refused, and the real driver configured as one machine with a valid token of another, genuinely enrolled machine never becomes ready (the client refuses the Welcome and the driver closes; no registration, no application frame, no run stored for the local machine). R22: the real driver renews the welcomed socket past its first lifetime, and an unrenewed connection is refused at its next handled frame. R23: two sends submitted during 120 injected seconds of network partition arrive once each after only the network is repaired, on a reconnect the driver makes by itself with the original lease. On Cloudflare the hosted worker conformance passed on the same commit; the Verifier did not run a Worker itself. Follow-up merged PR #476 (bb3fae831, v0.1.168) closed the wrong-machine redial finding: a wrong-machine Welcome now stops the link driver with no redial and the fault persists across a discovery flap (verified by Sol on commits 1-2 and independently reviewed by Neon across all 3 commits; see worklog-2026-11-28.html#link-calls-PR476).",
        "evidence": "evidence/2026-11-27-del-04-verification.md"
      }
    }
  }
});
