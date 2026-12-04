//! The enrolled machine's own link, asking to work in one workspace: central's
//! live workspace admission is what a person's allowance change must move.

use super::super::{NOW_SECONDS, fresh_request_id, machine_token};
use super::{LinkRoute, correlation, dial, read_wire, send_frame};
use crate::ConformanceResult as Result;
use central_link_protocol::{
    DataFrame, LinkFrame, LinkRequest, ReplyPayload, RequestPayload, SessionRequestProof,
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use fleet_identity_protocol::{OrganizationId, RegisterFleetSessionReply};
use reqwest_websocket::WebSocket;
use workspace_model::{
    Caller, RefusalReason, WorkspaceAnswer, WorkspaceOperation, WorkspaceRequest, WorkspaceResult,
};

/// Whether central let the machine's request into the workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum WorkspaceAdmission {
    Admitted,
    NotAllowed,
}

/// One open machine link and the next correlation it will use.
pub(super) struct MachineLink {
    socket: WebSocket,
    address: workspace_ids::SessionRef,
    proof: SessionRequestProof,
    serial: u16,
}

impl MachineLink {
    /// Dials `/link` with a bearer for the completed enrollment and waits for
    /// central's Welcome.
    pub(super) async fn open(
        client: &reqwest::Client,
        person_url: &str,
        organization: &str,
        machine: &str,
        enrollment: &str,
        grant_expires_at: i64,
        home: &str,
    ) -> Result<Self> {
        let token = machine_token(
            organization,
            machine,
            enrollment,
            NOW_SECONDS,
            grant_expires_at,
        )?;
        let mut socket = dial(client, &LinkRoute::Machine.sibling(person_url)?, &token).await?;
        if !matches!(
            read_wire(&mut socket, "machine Welcome").await?,
            LinkFrame::Data(DataFrame::Welcome { .. })
        ) {
            return Err(format!("{machine}: the machine link did not welcome it").into());
        }
        use crate::session_link_scenarios::{answer, call, register};
        let organization: OrganizationId = organization.to_owned().try_into()?;
        let mut registration = register("machine-admission-probe")?;
        registration.workspace_id = Some(home.parse()?);
        let reply =
            call::<RegisterFleetSessionRpc>(&mut socket, &organization, registration).await?;
        let RegisterFleetSessionReply::Registered {
            central_session_id,
            address,
            secret,
        } = answer::<RegisterFleetSessionRpc>(reply, &organization)?
        else {
            return Err("machine allowance probe could not register a session in its home".into());
        };
        Ok(Self {
            socket,
            address,
            proof: SessionRequestProof {
                central_session_id,
                secret,
            },
            serial: 0x0a00,
        })
    }

    /// Asks to create an area in `workspace` on the open link, so each call is
    /// a fresh write that central must admit before it applies.
    pub(super) async fn expect(
        &mut self,
        workspace: &str,
        expected: WorkspaceAdmission,
        label: &str,
    ) -> Result<()> {
        self.serial += 1;
        let correlation_id = correlation(self.serial)?;
        let request = LinkRequest::new(
            correlation_id.clone(),
            Caller::Session(self.address.clone()),
            RequestPayload::Workspace(WorkspaceRequest {
                request_id: Some(fresh_request_id(NOW_SECONDS)?.parse()?),
                workspace_id: Some(workspace.parse()?),
                operation: WorkspaceOperation::CreateArea {
                    name: format!("Admission probe {}", self.serial).try_into()?,
                    description: "Proves the machine may work here".to_owned().try_into()?,
                },
            }),
        )?
        .with_session_proof(self.proof.clone());
        send_frame(
            &mut self.socket,
            LinkFrame::Data(DataFrame::Request {
                request: Box::new(request),
            }),
        )
        .await?;
        let LinkFrame::Data(DataFrame::Reply {
            correlation_id: replied,
            result,
        }) = read_wire(&mut self.socket, "machine workspace reply").await?
        else {
            return Err(format!("{label}: the machine request got no reply").into());
        };
        if replied != correlation_id {
            return Err(format!("{label}: the reply answered another request").into());
        }
        let ReplyPayload::Workspace(reply) = *result else {
            return Err(format!("{label}: a workspace request got a mail reply").into());
        };
        let admission = match &reply.result {
            WorkspaceResult::Done(WorkspaceAnswer::Created { .. }) => WorkspaceAdmission::Admitted,
            WorkspaceResult::Refused(RefusalReason::WorkspaceNotAllowed) => {
                WorkspaceAdmission::NotAllowed
            }
            other => {
                return Err(format!("{label}: unexpected workspace result {other:?}").into());
            }
        };
        if admission != expected {
            return Err(
                format!("{label}: expected {expected:?}, central said {admission:?}").into(),
            );
        }
        Ok(())
    }
}
