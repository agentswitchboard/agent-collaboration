use std::sync::Arc;

use central_link_protocol::{SessionRequestProof, wake_rpc::SessionSecret};
use switchboard_message_custody::session_proof::{
    LocalSessionBindingFuture, RequestSessionProofFuture, RequestSessionProofProvider,
};
use workspace_ids::SessionRef;

#[expect(
    clippy::expect_used,
    reason = "A malformed fixed UUIDv7 is a fixture construction error."
)]
pub(crate) fn fixture_proof() -> SessionRequestProof {
    SessionRequestProof {
        central_session_id: "019f0000-0000-7000-8000-00000000003e"
            .parse()
            .expect("fixture Central session UUIDv7"),
        secret: SessionSecret::from_bytes(&[1; 32]),
    }
}

struct ScriptedSessionProof;

impl RequestSessionProofProvider for ScriptedSessionProof {
    fn current_local_binding<'call>(
        &'call self,
        _: &'call SessionRef,
    ) -> LocalSessionBindingFuture<'call> {
        Box::pin(async { Ok(()) })
    }

    fn current_proof<'call>(&'call self, _: &'call SessionRef) -> RequestSessionProofFuture<'call> {
        Box::pin(async { Ok(fixture_proof()) })
    }
}

pub(crate) fn fixture_session_proof() -> Arc<dyn RequestSessionProofProvider> {
    Arc::new(ScriptedSessionProof)
}
