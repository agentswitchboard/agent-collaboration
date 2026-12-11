//! Reading a range of a body kept by reference (R79): bounded like a page read (A15), for a
//! reader who may read the session. A range promises authorization and bounds only; whoever
//! uses a body reads all of it and checks it against the reference's hash.

use std::num::NonZeroU32;

use switchboard_session_payloads::BodyBlobId;
use workspace_ids::SessionReadAddress;

use crate::object_reader::{wire_enum, wire_object};
use crate::read_contract_version::ReadContractVersion;
use crate::read_endings::SessionCallResponse;

/// The most bytes one range read returns (A15: the page byte bound).
pub const BODY_RANGE_MAX_BYTES: u32 = 512 * 1024;

wire_object! {
    pub struct BodyRangeRequest {
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        pub blob_id: BodyBlobId,
        pub offset: u64,
        pub max_bytes: NonZeroU32,
    }
}

wire_enum! {
    pub enum BodyRangeBody {
        /// The bytes at `[offset, offset + bytes.len())` of a body of `total_bytes`.
        Range { offset: u64, total_bytes: u64, bytes: Vec<u8> },
        /// The body was released after its prompt ended before it was placed (R78).
        Released,
        /// No such body in this session.
        NotFound,
    }
}

/// The reply to a body range read.
pub type BodyRangeResponse = SessionCallResponse<BodyRangeBody>;
