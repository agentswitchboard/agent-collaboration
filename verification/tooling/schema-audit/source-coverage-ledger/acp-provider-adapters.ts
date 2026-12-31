import type { LedgerSection } from "../schema-audit-types.ts";

const R = "crates/acp-provider-adapters/src/";

export const section: LedgerSection = {
  root: "crates/acp-provider-adapters",
  files: [
    {
      file: `${R}cursor/cursor_behavior.rs`,
      disposition: { kind: "defines", owners: ["cursor-extra"] },
      note: "Cursor login, model discovery, command interpretation and extension selection",
    },
    { file: `${R}cursor/mod.rs`, disposition: { kind: "none" }, note: "module list" },
    {
      file: `${R}cursor/question_extension.rs`,
      disposition: { kind: "defines", owners: ["cursor-extra"] },
      note: "cursor/ask_question method, wire parameters and reply codec",
    },
    { file: `${R}lib.rs`, disposition: { kind: "none" }, note: "module list" },
    {
      file: `${R}model_reasoning_metadata.rs`,
      disposition: { kind: "defines", owners: ["cursor-extra"] },
      note: "Maps decoded Cursor cursor/list_available_models results to model reasoning metadata",
    },
    {
      file: `${R}selected_skill_content.rs`,
      disposition: { kind: "none" },
      note: "finds $skill tokens in Router prompt text (:29-39) and the one text block (:7-27); used by Cursor to rewrite selected skills as slash commands; defines no shape",
    },
    {
      file: `${R}standard_behavior.rs`,
      disposition: { kind: "none" },
      note: "default behavior: no metadata source, no auto mode, no skill classification (:9-59); no shape",
    },
  ],
  sendSites: [],
};
