import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-12",
  "title": "K5 · One core database, prefixed tables, old storage deleted",
  "destination": {
    "page": "index.html",
    "fragment": "DEL-12"
  },
  "scope": {
    "rules": [
      "R24",
      "R25"
    ],
    "issues": [
      { "id": "four-database-files", "title": "Five M2 database files on a Mac (dedicated chmod 0600 credentials.sqlite for machine_identity + session_credentials; queues-only machine_local.sqlite; zero secrets in provider-operations.sqlite per initiative/D110; M3 event-log DB separate)" },
      { "id": "every-core-table-prefixed", "title": "Every core table prefixed" },
      { "id": "old-mac-storage-deleted-first", "title": "Old Mac storage deleted first" }
    ],
    "verificationChecks": [
      "V13"
    ]
  },
  "implementation": {
    "closedIssues": [
      "every-core-table-prefixed",
      "old-mac-storage-deleted-first"
    ],
    "candidate": "f559c0e06a568c08cbd2d404f63817bb76d419d8"
  },
  "kind": "core"
});
