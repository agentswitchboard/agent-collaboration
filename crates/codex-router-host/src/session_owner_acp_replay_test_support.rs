//! Feed raw ACP updates through the real projection at load and activation.
use super::script::{LiveProjection, SCRIPTED_SESSION, ScriptHistory};
use provider_session_machines::{
    SessionGeneration,
    harness_lifecycle::{SessionLifecycleFact, SessionObservation},
};
use std::sync::Arc;
/// ACP `session/update` bodies: what a load replays, and what each activation streams.
#[derive(Default)]
pub(super) struct AcpTurns {
    pub(super) replay: Vec<serde_json::Value>,
    pub(super) live: Vec<serde_json::Value>,
}

/// A fresh real projection for one opened session, as the ACP reader keeps one per run.
fn acp_projection() -> acp_client_runtime::acp_projection_fixture::AcpProjectionFixture {
    acp_client_runtime::acp_projection_fixture::AcpProjectionFixture::new(
        SCRIPTED_SESSION,
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
    )
}

impl ScriptHistory for AcpTurns {
    fn load(&self) -> (Box<dyn LiveProjection>, Vec<SessionObservation>) {
        let (projection, replayed) =
            acp_client_runtime::acp_projection_fixture::AcpProjectionFixture::load(
                SCRIPTED_SESSION,
                Arc::new(acp_provider_adapters::StandardAcpBehavior),
                &self.replay,
            )
            .expect("the load replays its ACP history");
        (
            Box::new(Projection {
                inner: projection,
                updates: self.live.clone(),
            }),
            replayed.history,
        )
    }
    fn fresh(&self) -> Box<dyn LiveProjection> {
        Box::new(Projection {
            inner: acp_projection(),
            updates: self.live.clone(),
        })
    }
}
struct Projection {
    inner: acp_client_runtime::acp_projection_fixture::AcpProjectionFixture,
    updates: Vec<serde_json::Value>,
}
impl LiveProjection for Projection {
    fn activate(&mut self, run: SessionGeneration) -> Vec<SessionLifecycleFact> {
        for update in &self.updates {
            self.inner
                .observe(update)
                .expect("live ACP update projects");
        }
        self.inner.finish_turn().expect("live items finish");
        self.inner.take_live(run, None)
    }
}
