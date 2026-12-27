//! Private uploads and their storage receipts. Only the delivery reader receives bytes.
use crate::AdmittedPart;
use switchboard_session_payloads::{AttachmentId, Sha256Hex};
use workspace_ids::PersonId;

pub struct Upload {
    pub request_id: String,
    pub sender: PersonId,
    pub media_type: String,
    pub name: String,
    pub encoded_len: u64,
    pub encoded_hash: Sha256Hex,
    pub raw_hash: Vec<u8>,
    pub body: Vec<u8>,
}

pub struct StoredUpload {
    pub id: AttachmentId,
    pub sender: PersonId,
    pub encoded_len: u64,
    pub encoded_hash: Sha256Hex,
    pub bytes: u64,
    pub expires_at_ms: u64,
    pub claimed: bool,
}

pub struct AttachmentBody {
    pub part: AdmittedPart,
    pub hash: Vec<u8>,
    pub body: Vec<u8>,
}
