//! Serialized generation admission; every admitted relay shares its retirement signal.
use collaboration_protocol::CodexGeneration;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub struct NativeGenerationGate {
    state: Arc<Mutex<GenerationState>>,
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
    epoch: uuid::Uuid,
    generation: CodexGeneration,
    backend_path: PathBuf,
    retirement: CancellationToken,
}
impl NativeAdmission {
    #[must_use]
    pub fn schemas(&self) -> Option<Arc<codex_native_integration::NativePayloadSchemas>> {
        self.schemas.clone()
    }
    #[must_use]
    pub fn epoch(&self) -> uuid::Uuid {
        self.epoch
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
}
impl NativeGenerationGate {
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
        let epoch = uuid::Uuid::parse_str(&String::from(crate::new_service_uuid()?))
            .map_err(io::Error::other)?;
        self.activate_with_epoch(generation, backend_path, schemas, epoch)
    }

    pub fn activate_with_epoch(
        &self,
        generation: CodexGeneration,
        backend_path: PathBuf,
        schemas: Option<Arc<codex_native_integration::NativePayloadSchemas>>,
        epoch: uuid::Uuid,
    ) -> io::Result<()> {
        if epoch.get_version_num() != 7 || epoch.get_variant() != uuid::Variant::RFC4122 {
            return Err(io::Error::other("native child epoch must be UUIDv7"));
        }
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
            epoch,
            generation,
            backend_path,
            retirement: CancellationToken::new(),
        });
        Ok(())
    }
    pub fn has_live_turn(&self, thread: &str, turn: &str) -> bool {
        let approvals = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .approvals
            .clone();
        approvals.is_some_and(|registry| registry.has_live_turn(thread, turn))
    }
    pub fn acquire(&self) -> io::Result<NativeAdmission> {
        self.state
            .lock()
            .map_err(|_| io::Error::other("generation admission unavailable"))?
            .accepting
            .clone()
            .ok_or_else(|| io::Error::other("native backend unavailable"))
    }
    pub fn retire(&self) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("generation admission unavailable"))?;
        if let Some(admission) = state.accepting.take() {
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
