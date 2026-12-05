use central_link_protocol::session_create_rpc::{
    CreateRemoteSessionReply, CreateRemoteSessionRequest,
};

use super::PersonLinkClient;
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};

impl PersonLinkClient {
    /// Creates a provider session on a target Mac in this organization as the signed-in Owner.
    pub async fn create_remote_session(
        &mut self,
        request: CreateRemoteSessionRequest,
    ) -> Result<CreateRemoteSessionReply, PersonLinkError> {
        let response = self
            .call(PersonCall::CreateSession(Box::new(request)))
            .await
            .map_err(|failure| failure.read_error())?;
        match response {
            PersonReply::SessionCreated(reply) => Ok(reply),
            _ => Err(PersonLinkError::Protocol),
        }
    }
}
