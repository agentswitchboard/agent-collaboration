//! Caller-generated request IDs identify an operation even if its reply never arrives.
use crate::{ReadContractVersion, object_reader::wire_object};
pub use switchboard_session_payloads::side_fork::{
    SideDisposeRefusalReason, SideDisposeReply, SideForkFailureReason, SideForkRefusalReason,
    SideForkReply, SideKeepRefusalReason, SideKeepReply, SideSessionState, SideStatusReply,
};
use workspace_ids::{RequestId, SessionReadAddress, SideLeaseId};

wire_object! {
    pub struct SideForkRequest {
        pub read_version: ReadContractVersion,
        pub address: SessionReadAddress,
        pub request_id: RequestId,
    }
}

wire_object! {
    pub struct SideKeepRequest {
        pub read_version: ReadContractVersion,
        pub child: SessionReadAddress,
        pub lease_id: SideLeaseId,
        pub request_id: RequestId,
    }
}

wire_object! {
    pub struct SideDisposeRequest {
        pub read_version: ReadContractVersion,
        pub child: SessionReadAddress,
        pub lease_id: SideLeaseId,
        pub request_id: RequestId,
    }
}

wire_object! {
    pub struct SideStatusRequest {
        pub read_version: ReadContractVersion,
        pub address: SessionReadAddress,
        pub request_id: RequestId,
    }
}

#[cfg(test)]
#[path = "side_fork_test.rs"]
mod tests;

pub enum SideOperation {
    Fork(SideForkRequest),
    Keep(SideKeepRequest),
    Dispose(SideDisposeRequest),
    Status(SideStatusRequest),
}

impl SideOperation {
    pub fn target(&self) -> (&SessionReadAddress, ReadContractVersion, &RequestId) {
        match self {
            Self::Fork(q) => (&q.address, q.read_version, &q.request_id),
            Self::Keep(q) => (&q.child, q.read_version, &q.request_id),
            Self::Dispose(q) => (&q.child, q.read_version, &q.request_id),
            Self::Status(q) => (&q.address, q.read_version, &q.request_id),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub enum SideAnswer {
    Fork(SideForkReply),
    Keep(SideKeepReply),
    Dispose(SideDisposeReply),
    Status(SideStatusReply),
}
