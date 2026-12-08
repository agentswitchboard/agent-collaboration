import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: "DEL-12",
  title: "B · Each agent fills the item, and memory keeps every item at its place",
  destination: { page: 'm3-m4-deliverables.html', fragment: 'd-ss12' },
  scope: {
    needs: ["U6","U8"],
    rules: ["R24","R25","R28","R32"],
    designItems: ["M11","M12"],
    issues: [
      { id: "cut-to-the-size-limits", title: "Every item cut to the size limits and fitting one frame (R32)" },
      { id: "acp-adapter-carries-tool-input-output-change-and-files", title: "ACP adapter carries tool input output change and files" },
      { id: "item-ids-from-the-agent-where-safe", title: "Item ids from the agent where safe" },
      { id: "memory-keeps-each-item-at-its-first-place-under-its-group", title: "Memory keeps each item at its first place under its group" },
      { id: "a-real-turn-on-the-debug-router-read-through-the-types", title: "A real turn on the debug Router read through the types" },
    ],
    verificationChecks: ["V13","V14","V15","V19"],
  },
});
