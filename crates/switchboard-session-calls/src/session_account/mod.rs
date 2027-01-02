//! Addressed account calls for version three.

use crate::{ReadContractVersion, object_reader::wire_object, session_client::ClientReply};
pub use switchboard_session_payloads::session_account::*;
use workspace_ids::SessionReadAddress;

wire_object! {
    pub struct SessionAccountOptionsRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
    }
}

wire_object! {
    pub struct SessionAccountSwitchRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        pub request_id: String,
        pub target_profile_id: Option<String>,
        pub timing: AccountSwitchTiming,
    }
}

pub type SessionAccountOptionsResponse = ClientReply<SessionAccountOptions>;
pub type SessionAccountSwitchResponse = ClientReply<SessionAccountSwitchOutcome>;
