//! Composes interactive-session admission's bearer port over the Host's live Hop 1 token
//! registry and the Router root's persistent token files.

use std::{path::PathBuf, sync::Arc};

use collaboration_protocol::SessionRef;
use collaboration_service::{PersistentTokenError, SessionMcpTokenRegistry};
use interactive_session_token_file::InteractiveSessionTokenFiles;
use switchboard_session_registration::{
    BearerAdoption, BearerFileRefusal, BearerlessCallsEnded, InteractiveSessionBearers,
};

/// The persistent bearer custody admission and startup reload use.
pub struct HostInteractiveSessionBearers {
    registry: Arc<SessionMcpTokenRegistry>,
    files: InteractiveSessionTokenFiles,
}

impl HostInteractiveSessionBearers {
    #[must_use]
    pub fn new(registry: Arc<SessionMcpTokenRegistry>, router_root: PathBuf) -> Self {
        Self {
            registry,
            files: InteractiveSessionTokenFiles::new(router_root),
        }
    }
}

impl HostInteractiveSessionBearers {
    /// Pairs a refusal with the repair for exactly what was refused.
    fn refusal(&self, session: &SessionRef, error: PersistentTokenError) -> BearerFileRefusal {
        let next_step = match &error {
            PersistentTokenError::File(file) => file.next_step(),
            PersistentTokenError::BoundToAnotherSession => format!(
                "Remove {}, then run `codex-router session admit` again to write a new token",
                self.files
                    .path_for(&String::from(session.session_id.clone()))
                    .display()
            ),
            PersistentTokenError::Generate(_) => {
                "Run `codex-router session admit` again".to_owned()
            }
        };
        if matches!(
            &error,
            PersistentTokenError::File(interactive_session_token_file::TokenFileError::Io { .. })
        ) {
            BearerFileRefusal::temporary_io(error, next_step)
        } else {
            BearerFileRefusal::new(error, next_step)
        }
    }
}

impl InteractiveSessionBearers for HostInteractiveSessionBearers {
    fn require_bearer(&self, session: &SessionRef) -> bool {
        self.registry.require_bearer_token(session)
    }

    fn bearerless_calls_ended<'call>(
        &'call self,
        session: &'call SessionRef,
    ) -> BearerlessCallsEnded<'call> {
        Box::pin(self.registry.bearerless_calls_ended(session))
    }

    fn release_bearer_requirement(&self, session: &SessionRef) {
        self.registry.release_bearer_requirement(session);
    }

    fn issue(&self, session: &SessionRef) -> Result<PathBuf, BearerFileRefusal> {
        self.registry
            .issue_persistent_token(session.clone(), &self.files)
            .map_err(|error| self.refusal(session, error))?;
        Ok(self
            .files
            .path_for(&String::from(session.session_id.clone())))
    }

    fn adopt(&self, session: &SessionRef) -> Result<BearerAdoption, BearerFileRefusal> {
        match self
            .registry
            .adopt_persistent_token(session.clone(), &self.files)
        {
            Ok(true) => Ok(BearerAdoption::Rebound),
            Ok(false) => Ok(BearerAdoption::Missing),
            Err(error) => Err(self.refusal(session, error)),
        }
    }

    fn believe(&self, session: &SessionRef) {
        self.registry.admit_interactive_chat(session);
    }

    fn believe_only(&self, sessions: Vec<SessionRef>) {
        self.registry.replace_admitted_interactive_chats(sessions);
    }
}
