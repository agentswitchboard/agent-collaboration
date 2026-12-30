//! The Router's servers in the settings of Claude and Codex, and which programs a Router started.
//! One owner for the names; no file is read or written here.

mod local_caller_identity;
pub use local_caller_identity::{
    AntigravityChatIds, ClaudeRunSessionClaim, KnownInteractiveProgram, NestedAgentAncestor,
    ObservedProcessSignature, ObservedRunKey, ObservedSignatureCategory, OldCallerAnswer,
    ProgramClassification, ShadowEvidence, ShadowRefusalReason, ShadowVerdict,
    classify_program_signature, disagrees_with_old_answer, evaluate_shadow_verdict,
    extract_antigravity_chat_ids, extract_codex_chat_id, nested_agent_ancestor,
    validate_observed_chat_id,
};
mod codex;
mod router_descent;
mod router_servers;

pub use codex::codex_thread_servers;
pub use router_descent::{RouterDescent, RunningProgram, router_descent};
pub use router_servers::{RouterTools, is_router_address_of_this_mac, json_server_url};
