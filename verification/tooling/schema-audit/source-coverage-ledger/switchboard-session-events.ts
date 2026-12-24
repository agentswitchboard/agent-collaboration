import type { LedgerSection } from "../schema-audit-types.ts";

export const section: LedgerSection = {
  root: "crates/switchboard-session-events",
  files: [
    {
      file: "crates/switchboard-session-events/src/provider_session_event_hub.rs",
      disposition: { kind: "converts", owners: ["router-vocabulary"] },
      note: "N5 maps TurnOutcome to SessionState in the live history.",
    },
    {
      file: "crates/switchboard-session-events/src/provider_session_live_reads.rs",
      disposition: { kind: "reads", owners: ["router-vocabulary"] },
      note: "Reads live history and captures subscriptions without consulting session storage.",
    },
    {
      file: "crates/switchboard-session-events/src/provider_session_inventory_metadata.rs",
      disposition: { kind: "reads", owners: ["router-vocabulary"] },
      note: "parses SessionTitleMetadata from item text JSON (:36, :65-82); JSON-in-string reader",
    },
  ],
  sendSites: [],
};
