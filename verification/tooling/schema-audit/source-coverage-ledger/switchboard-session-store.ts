import type { LedgerSection } from "../schema-audit-types.ts";

export const contracts: LedgerSection = {
  root: "crates/switchboard-session-store-contracts",
  files: [
    {
      file: "crates/switchboard-session-store-contracts/src/conversation_operation_projection.rs",
      disposition: { kind: "none" },
      note: "conversation_operation_snapshot l5: typed field copy ProviderOperationRecord to ConversationOperationSnapshot (queue_state and input_id set None l17-18); no serde round trip",
    },
    {
      file: "crates/switchboard-session-store-contracts/src/provider_operation_record.rs",
      disposition: { kind: "none" },
      note: "ProviderOperationRecord holds typed stored metadata. The store owns SQL encoding and the projector owns the public snapshot.",
    },
    {
      file: "crates/switchboard-session-store-contracts/src/provider_session_record.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "ProviderSessionRecord validates the endpoint, account pin and identities on write and decode.",
    },
  ],
  sendSites: [],
};

export const section: LedgerSection = {
  root: "crates/switchboard-session-store",
  files: [
    {
      file: "crates/switchboard-session-store/src/provider_operation_store.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "The store encodes typed records as JSON, decodes the binding and reconstructs the target from three columns.",
    },
    {
      file: "crates/switchboard-session-store/src/provider_session_record.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "The SQLite store encodes and decodes the policy, creator and approver as JSON columns and reconstructs the session reference. requested_model and requested_effort are nullable text, replaced together on a model change.",
    },
  ],
  sendSites: [],
};
