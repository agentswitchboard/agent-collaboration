import type { LedgerSection } from "../schema-audit-types.ts";

export const section: LedgerSection = {
  root: "crates/switchboard-harness-controller",
  files: [
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Coordinates request admission, custody and settlement.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_conversation_backend.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Handles load, resume, close, prompt, cancel, lookup, wait and reconciliation. Host authenticates creates.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_operation_failure.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Projects setting dispositions, failure kinds, effects and correlation identifiers.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_prompt_contents.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Converts prepared pushes and protocol prompts to session event model input.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_session_inspection.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Projects the session state, model choices and effective settings.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_session_lifecycle.rs",
      disposition: { kind: "none" },
      note: "Resumes and closes sessions through the session owner.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_session_scratch.rs",
      disposition: { kind: "none" },
      note: "Calls the injected scratch preparer before create.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_settings_control.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Maps setting requests, their outcomes and command failures.",
    },
    {
      file: "crates/switchboard-harness-controller/src/provider_model_catalog.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Converts advertised model choices and reasoning metadata to catalog entries.",
    },
    {
      file: "crates/switchboard-harness-controller/src/provider_operation_settlement.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Maps provider settings, permission mode and auto realization into protocol records.",
    },
    {
      file: "crates/switchboard-harness-controller/src/provider_queue_operation_registry.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Builds queue previews and queued operation snapshots.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_operation_finish.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Filters unsupported terminal stop reasons before persistence.",
    },
    {
      file: "crates/switchboard-harness-controller/src/external_provider_supervisor/provider_conversation_create.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Maps requested settings and created session identities.",
    },
    {
      file: "crates/switchboard-harness-controller/src/session_owner_door.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "Converts the provider identity for session publication.",
    },
  ],
  sendSites: [],
};
