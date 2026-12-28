//! Pure, shared vocabulary for Router-owned agent sessions.

mod approval_choice;
mod capability_report;
mod harness_request_payloads;
mod input_identity;
mod interaction_request;
pub mod item_size_bounds;
pub use harness_request_payloads::{CanonicalRequestPayloads, HarnessRequestPayloads};
pub mod managed_interaction_refusal;
mod prompt_content;
mod provider_offers;
mod provider_skill;
pub use provider_offers::{OfferedCommand, ProviderOffers};
mod provider_submission;
mod question_response;
mod session_event;
mod session_item_draft;
pub mod session_profile_codec;
mod session_settings;
mod session_state;

pub use approval_choice::*;
pub use capability_report::*;
pub use input_identity::*;
pub use interaction_request::*;
pub use managed_interaction_refusal::ExternalProviderApprovalRefusalReason;
pub use message_board::{Identity, SessionRef};
pub use prompt_content::*;
pub use provider_skill::*;
pub use provider_submission::*;
pub use question_response::*;
pub use session_event::*;
pub use session_item_draft::{
    DraftItemBody, ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact,
};
pub use session_settings::*;
pub use session_state::*;
