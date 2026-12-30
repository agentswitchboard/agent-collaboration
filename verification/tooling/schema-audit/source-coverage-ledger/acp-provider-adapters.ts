import type { LedgerSection } from "../schema-audit-types.ts";

const R = "crates/acp-provider-adapters/src/";

export const section: LedgerSection = {
  root: "crates/acp-provider-adapters",
  files: [
    {
      file: `${R}cursor_behavior.rs`,
      disposition: { kind: "defines", owners: ["cursor-extra"] },
      note: "method names cursor_login (:21) and cursor/list_available_models (:33); auto permission realized by mode agent (:42-52); /name slash-command rewrite of selected skills (:67-107); command description-suffix skill classifier (:158-193)",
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
