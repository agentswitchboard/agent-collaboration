import type { InventoryRow } from "../schema-audit-types.ts";

const R = "crates/acp-provider-adapters/src/";
const N12 = [{ part: "N12" }, { part: "N6" }] as const;

export const rows: InventoryRow[] = [
  {
    file: `${R}cursor/question_extension.rs`,
    line: 13,
    owner: "cursor-extra",
    kind: "rust-type",
    defines:
      "CursorAskQuestionWire, CursorQuestionWire, CursorChoiceWire (cursor/ask_question params)",
    usedBy: [{ part: "N6" }],
    duplicateGroup: "cursor-extras",
    disposition: "boundary-encoding",
  },
  {
    file: `${R}cursor/question_extension.rs`,
    line: 70,
    owner: "cursor-extra",
    kind: "hand-json",
    defines:
      "CursorQuestionReplyCodec: ordered answers and endings to {outcome:{outcome: answered|skipped|cancelled}} json!",
    usedBy: [{ part: "N6" }, { part: "N7" }],
    duplicateGroup: "cursor-extras",
    disposition: "boundary-encoding",
  },
  {
    file: `${R}model_reasoning_metadata.rs`,
    line: 13,
    owner: "cursor-extra",
    kind: "rust-type",
    defines:
      "CursorModels, CursorModel, CursorOption, CursorChoice (L100-L125): hand-written partial Deserialize of the cursor/list_available_models response, applied straight to the raw response Value at L130: a second definition of that Cursor wire contract (Cursor has no authoritative definition to pin, a separate no-authoritative-definition finding)",
    usedBy: [...N12],
    duplicateGroup: "cursor-extras",
    disposition: "duplicate",
    fixedBy: "D1",
  },
  {
    file: `${R}model_reasoning_metadata.rs`,
    line: 13,
    owner: "cursor-extra",
    kind: "content-parser",
    defines:
      "decode_cursor_models and cursor_reasoning (:160): maps the already decoded CursorModels (the L100 decoder) to ModelReasoningMetadata, picking the effort or thought_level select option by id and category",
    usedBy: [...N12],
    duplicateGroup: "cursor-extras",
    disposition: "boundary-encoding",
  },
  {
    file: `${R}cursor/cursor_behavior.rs`,
    line: 47,
    owner: "cursor-extra",
    kind: "method-table",
    defines: "cursor_login auth method id and cursor/list_available_models method name",
    usedBy: [{ part: "N6" }],
    duplicateGroup: "cursor-extras",
    disposition: "boundary-encoding",
  },
  {
    file: `${R}cursor/cursor_behavior.rs`,
    line: 204,
    owner: "cursor-extra",
    kind: "content-parser",
    defines:
      "classify_command: reads the Cursor available_commands description suffix by hand ( (project skill) Repo, (user skill) User, (builtin skill) and (skill) System; (team), (global), (project), (user) and copy-request-id are non-skills; anything else UnrecognizedMetadata)",
    usedBy: [...N12],
    duplicateGroup: "cursor-extras",
    disposition: "boundary-encoding",
  },
];
