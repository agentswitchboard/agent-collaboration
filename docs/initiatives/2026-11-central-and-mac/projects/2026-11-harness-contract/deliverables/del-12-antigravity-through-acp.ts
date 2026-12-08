import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  "id": "DEL-12",
  "title": "Antigravity through ACP",
  "destination": {
    "page": "program-design.html",
    "fragment": "acp-agents"
  },
  "scope": {
    "rules": [
      "R22",
      "R26",
      "R42",
      "R43"
    ],
    "issues": [
      { "id": "parameterized-acp-agent-config", "title": "Parameterize ACP harness for built-in and configured agents (D82)" },
      { "id": "antigravity-acp-neon-and-constraints", "title": "Run Antigravity on ACP with Neon model, stdio MCP injection, load model re-apply, and steer handling (D83, D87)" }
    ],
    "verificationChecks": [
      "V10",
      "V4",
      "V9"
    ]
  },
  "kind": "core"
});
