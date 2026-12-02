//! `notice_cadence_set`: one immediate Central mail write that sets how often Central writes
//! board notices into the calling session (notices/DEL-01, V1 Case 1).
use central_tool_port::{
    CentralMailOperation, CentralMailRequest, CentralToolPayload, LinkRefusal, RequestId,
};
use switchboard_coordination_ports::notice_tools::NoticeCadenceSetArguments;
use switchboard_workspace_ports::link_tool_result::LinkToolOutput;

use super::{LinkToolOperations, link_tool_output, mint_request_id};

impl LinkToolOperations {
    /// `notice_cadence_set`: one immediate SetNoticeCadence under the caller's own request ID,
    /// unchanged, or else a fresh UUIDv7 from the injected clock (R11). Readiness is checked
    /// before the caller, as for every Central-backed tool.
    pub async fn set_notice_cadence(&self, input: NoticeCadenceSetArguments) -> LinkToolOutput {
        let NoticeCadenceSetArguments {
            caller_session_id,
            cadence,
            request_id,
        } = input;
        link_tool_output(
            self.submit(caller_session_id, |services| {
                let request_id: RequestId = match request_id {
                    Some(request_id) => request_id,
                    None => mint_request_id(services.clock.as_ref())
                        .ok_or(LinkRefusal::RequestIdUnavailable)?,
                };
                Ok(CentralToolPayload::Mail(CentralMailRequest {
                    request_id,
                    operation: CentralMailOperation::SetNoticeCadence { cadence },
                }))
            })
            .await,
        )
    }
}
