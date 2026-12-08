import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-11",
  "title": "Claude through its SDK",
  "destination": {
    "page": "index.html",
    "fragment": "pieces-table"
  },
  "scope": {
    "rules": [
      "R22",
      "R26",
      "R42"
    ],
    "issues": [
      { "id": "claude-sdk-harness-behind-contract", "title": "Implement Claude SDK harness behind the provider contract (initiative/D40, initiative/D107)" },
      { "id": "claude-sdk-steer-and-setting-truth", "title": "Support non-interrupting steer and truthful setting readback on Claude SDK" },
      { "id": "claude-sdk-fills-m3-session-item", "title": "Fill the shared M3 typed session item with full tool detail identical to ACP client (initiative/D107)" },
      { "id": "claude-sdk-rerecord-examples", "title": "Re-record Claude's published M3 session examples through the native SDK harness (initiative/D107)" },
      { "id": "retire-claude-acp-adapter-route", "title": "Retire the @agentclientprotocol/claude-agent-acp route once the Claude SDK route passes (initiative/D107)" }
    ],
    "verificationChecks": [
      "V1",
      "V4",
      "V9"
    ]
  },
  "kind": "core"
});
