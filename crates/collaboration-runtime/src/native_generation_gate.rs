//! Serialized generation admission; every admitted relay shares its retirement signal.
use collaboration_protocol::CodexGeneration;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub struct NativeGenerationGate {
    state: Arc<Mutex<GenerationState>>,
    published_by_gate: bool,
    /// Keeps the server from being stopped while this copy of the gate is held.
    _in_use: Option<Arc<dyn Send + Sync>>,
}
#[derive(Default)]
struct GenerationState {
    last_generation: Option<CodexGeneration>,
    approvals: Option<codex_acp_adapter::CodexApprovals>,
    accepting: Option<NativeAdmission>,
}
#[derive(Clone)]
pub struct NativeAdmission {
    schemas: Option<Arc<codex_native_integration::NativePayloadSchemas>>,
    generation: CodexGeneration,
    backend_path: PathBuf,
    retirement: CancellationToken,
    closing: CancellationToken,
    published_by_gate: bool,
}
impl NativeAdmission {
    pub(crate) fn is_published_by_gate(&self) -> bool {
        self.published_by_gate
    }
    #[must_use]
    pub fn schemas(&self) -> Option<Arc<codex_native_integration::NativePayloadSchemas>> {
        self.schemas.clone()
    }
    #[must_use]
    pub fn generation(&self) -> &CodexGeneration {
        &self.generation
    }
    #[must_use]
    pub fn backend_path(&self) -> &Path {
        &self.backend_path
    }
    #[must_use]
    pub fn retirement(&self) -> CancellationToken {
        self.retirement.clone()
    }
    /// Cancelled once the server takes no new turn. Its running turns still end on it, so
    /// its connections stay until it is retired.
    #[must_use]
    pub fn closing(&self) -> CancellationToken {
        self.closing.clone()
    }
}
impl NativeGenerationGate {
    /// The gate of a managed account's server. It opens only once that server is ready with
    /// its schema, and no endpoint description names the server.
    #[must_use]
    pub fn for_account_server() -> Self {
        Self {
            state: Arc::default(),
            published_by_gate: true,
            _in_use: None,
        }
    }
    /// The same gate for work that is about to be sent. The server is not stopped for a new
    /// login before the work is done with it and drops `lease`.
    #[must_use]
    pub fn for_work(&self, lease: impl Send + Sync + 'static) -> Self {
        Self {
            _in_use: Some(Arc::new(lease)),
            ..self.clone()
        }
    }
    pub(crate) fn track_approvals(
        &self,
        approvals: codex_acp_adapter::CodexApprovals,
    ) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("generation admission unavailable"))?;
        if let Some(generation) = &state.last_generation {
            approvals.generation_started(generation);
        }
        state.approvals = Some(approvals);
        Ok(())
    }

    pub fn activate(
        &self,
        generation: CodexGeneration,
        backend_path: PathBuf,
        schemas: Option<Arc<codex_native_integration::NativePayloadSchemas>>,
    ) -> io::Result<()> {
        if !backend_path.is_absolute() {
            return Err(io::Error::other("backend path must be absolute"));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("generation admission unavailable"))?;
        if state.accepting.is_some() {
            return Err(io::Error::other("retire the accepting generation first"));
        }
        if let Some(previous) = &state.last_generation
            && (previous.service_epoch != generation.service_epoch
                || u64::from(generation.generation) <= u64::from(previous.generation))
        {
            return Err(io::Error::other(
                "generation must advance within this service epoch",
            ));
        }
        if let Some(approvals) = &state.approvals {
            approvals.generation_started(&generation);
        }
        state.last_generation = Some(generation.clone());
        state.accepting = Some(NativeAdmission {
            schemas,
            generation,
            backend_path,
            retirement: CancellationToken::new(),
            closing: CancellationToken::new(),
            published_by_gate: self.published_by_gate,
        });
        Ok(())
    }
    pub fn acquire(&self) -> io::Result<NativeAdmission> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("generation admission unavailable"))?
            .accepting
            .clone()
            .filter(|admission| !admission.closing.is_cancelled())
            .ok_or_else(|| io::Error::other("native backend unavailable"))
    }
    /// Admit nobody any more, before the server is told to stop. Those who are connected keep
    /// their connection for the turns that run, and begin no new one.
    pub fn close(&self) -> io::Result<()> {
        let state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("generation admission unavailable"))?;
        if let Some(admission) = &state.accepting {
            admission.closing.cancel();
        }
        Ok(())
    }
    pub fn retire(&self) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("generation admission unavailable"))?;
        if let Some(admission) = state.accepting.take() {
            admission.closing.cancel();
            admission.retirement.cancel();
        }
        Ok(())
    }
}
impl Drop for GenerationState {
    fn drop(&mut self) {
        if let Some(admission) = &self.accepting {
            admission.retirement.cancel();
        }
    }
}

#[cfg(test)]
#[path = "native_generation_gate_test.rs"]
mod tests;
