import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-01",
  "title": "K1 · One machine identity and the session address",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-01"
  },
  "scope": {
    "rules": [
      "R44",
      "R45",
      "R46",
      "R47"
    ],
    "issues": [
      { "id": "machine-id-minted-once-in-the-core-database", "title": "Mint machine_identity once in dedicated chmod 0600 credentials.sqlite (moved out of queues-only machine_local.sqlite per initiative/D110)" },
      { "id": "no-old-identity-read", "title": "Do not read the old identity" },
      { "id": "local-and-machine-address-resolve-the-same", "title": "Resolve local and machine addresses consistently" },
      { "id": "unknown-and-ambiguous-session-refused", "title": "Refuse unknown or ambiguous sessions" }
    ],
    "verificationChecks": [
      "V1"
    ]
  },
  "implementation": {
    "closedIssues": [
      "machine-id-minted-once-in-the-core-database",
      "unknown-and-ambiguous-session-refused"
    ],
    "candidate": "5835d9a86eb75112110ee7ab169354c39838f462"
  },
  "kind": "core"
});
