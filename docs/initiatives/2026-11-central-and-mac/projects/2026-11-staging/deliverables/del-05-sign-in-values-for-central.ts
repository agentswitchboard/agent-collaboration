import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-05",
  "title": "Sign-in's values for central's private configuration, per pair",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-05"
  },
  "scope": {
    "rules": [
      "R9"
    ],
    "issues": [
      { "id": "issuer-audience-jwks-machine-audience-service-id-per-pair", "title": "Set issuer, audience, JWKS, and service ID per pair" }
    ],
    "verificationChecks": [
      "V8"
    ]
  },
  // 2026-12-07, M0/M1 Lead baaccc59: the values live in the private record (step P2). Both pairs' Centrals
  // admit sign-in-issued tokens at switchboard 57897750 (IL acceptance 3 Dec), which shows the values were
  // set. The values themselves were not reread for this record.
  "implementation": {
    "closedIssues": [
      "issuer-audience-jwks-machine-audience-service-id-per-pair"
    ],
    "candidate": "578977504dc12c84deff5982542509facf4e8ff9",
    "evidence": [
      "../../work-logs/2026-12-04-initiative-worklog.html#ver-staging-del03"
    ]
  },
  "verification": {
    "build": "578977504dc12c84deff5982542509facf4e8ff9",
    "outcomes": {
      "V8": {
        "kind": "blocked",
        "reason": "Recorded: on a02 an agent signed in under the tailnet rpID, Macs were admitted with sign-in-issued tokens and a refresh moved generation 1 to 2; on a03, agent sign-in through the entry and two Macs admitted. Open: V8 case 3 on a03. No receipt records a first machine-token refresh on the Cloudflare pair. That one observation closes this check here and on staging/DEL-03."
      }
    }
  },
  "kind": "core"
});
