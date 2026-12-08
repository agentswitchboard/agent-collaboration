import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-02",
  "title": "Codex behind the provider interface (Schema Lead)",
  "destination": {
    "page": "moved-records.html",
    "fragment": "DEL-02"
  },
  "scope": {
    "rules": [
      "R16",
      "R17",
      "R18",
      "R20",
      "R22",
      "R23",
      "R25",
      "R26"
    ],
    "issues": [
      { "id": "codex-provider-on-generated-formats", "title": "Codex provider on generated formats" },
      { "id": "no-codex-crate-imported", "title": "Avoid importing the Codex crate" },
      { "id": "router-defined-close", "title": "Define close in Router" },
      { "id": "queue-refused-with-alternatives", "title": "Refuse a queue request and name the alternatives" },
      { "id": "paired-client-actions-recorded", "title": "Paired client actions recorded" },
      { "id": "codex-fills-m3-session-item-and-examples", "title": "Fill the shared M3 typed session item with full tool detail and record Codex Luna examples (initiative/D93, initiative/D108)" }
    ],
    "verificationChecks": [
      "V1",
      "V2",
      "V3",
      "V4"
    ]
  },
  "kind": "core"
});
