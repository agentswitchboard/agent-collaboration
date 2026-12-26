//! The body range read (R79) as the command owner answers it, prepared for the server's own
//! hand-over (`mac-cutover/DEL-16`): a range of a body kept by reference, for a caller who may
//! read the session, released only while the authority it was admitted under still holds.
//!
//! Every ending keeps its meaning (R57, R71). A caller who may not read the session gets the
//! one refusal; a log that cannot answer before the session is looked up is the machine-wide
//! unavailable ending; a body read the store cannot answer is the session's unavailable ending,
//! never "no such body"; a released or missing body is said as such.

use std::sync::Arc;

use switchboard_session_calls::{
    AuthorizedSessionEnding, BODY_RANGE_MAX_BYTES, BodyRangeBody, BodyRangeRequest,
    BodyRangeResponse, MachineReadEnding, SessionCallResponse, SessionReadEnding,
    UnavailableReason,
};
use switchboard_session_events::SessionLogReadError;
use switchboard_session_log::BodyBlobRead;
use switchboard_session_ports::{GuardedReply, VerifiedReadPrincipal};
use switchboard_session_read_service::GateBarrier;

use crate::command_core::{NotAdmitted, READ};
use crate::command_service::SessionCommandService;

fn refused() -> BodyRangeResponse {
    SessionCallResponse::Ending {
        ending: SessionReadEnding::Refused,
    }
}

const fn unavailable_reason(error: SessionLogReadError) -> UnavailableReason {
    match error {
        SessionLogReadError::Recovering => UnavailableReason::Recovering,
        SessionLogReadError::Unavailable(_) => UnavailableReason::StoreUnavailable,
    }
}

impl SessionCommandService {
    /// A body range reply and the barrier it must pass at hand-over. A reply made before the
    /// caller was authorized says nothing about the session and is handed over as it is; any
    /// other is handed over only while the caller's authority holds, and is the one refusal
    /// once it does not.
    pub async fn read_body_range_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: BodyRangeRequest,
    ) -> GuardedReply<BodyRangeResponse> {
        let core = &self.core;
        let admitted = match core
            .admit(principal, &request.address, request.read_version, READ)
            .await
        {
            Ok(admitted) => admitted,
            Err(NotAdmitted::Refused) => return GuardedReply::unfenced(refused()),
            Err(NotAdmitted::Unavailable(reason)) => {
                return GuardedReply::unfenced(SessionCallResponse::PreTargetEnding {
                    ending: MachineReadEnding::Unavailable {
                        machine_id: core.machine_id.clone(),
                        reason,
                    },
                });
            }
        };
        let max = u64::from(request.max_bytes.get().min(BODY_RANGE_MAX_BYTES));
        let body = core
            .writer
            .read_body_blob(
                &admitted.log_key,
                &request.blob_id,
                request.offset,
                Some(max),
            )
            .await;
        let reply = match body {
            Ok(read) => SessionCallResponse::Ok {
                address: request.address,
                unreadable_waiting: None,
                waiting_prompts: Vec::new(),
                body: match read {
                    BodyBlobRead::Bytes { total_bytes, bytes } => BodyRangeBody::Range {
                        offset: request.offset,
                        total_bytes,
                        bytes,
                    },
                    BodyBlobRead::Released => BodyRangeBody::Released,
                    BodyBlobRead::NotFound => BodyRangeBody::NotFound,
                },
            },
            Err(error) => SessionCallResponse::Ending {
                ending: SessionReadEnding::Authorized {
                    ending: AuthorizedSessionEnding::Unavailable {
                        address: request.address,
                        reason: unavailable_reason(error),
                    },
                },
            },
        };
        GuardedReply::fenced(
            reply,
            Arc::new(GateBarrier::new(Arc::clone(&core.gate), admitted.fence)),
            refused(),
        )
    }
}
