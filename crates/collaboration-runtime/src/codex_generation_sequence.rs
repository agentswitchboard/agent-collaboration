//! One counter that numbers every Codex server of a runtime. Two servers never share a
//! generation, so a caller that compares generations never takes one server for another.
use collaboration_protocol::{CodexGeneration, GenerationNumber, UuidIdentity};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone)]
pub struct CodexGenerationSequence {
    service_epoch: UuidIdentity,
    last: Arc<AtomicU64>,
}

impl CodexGenerationSequence {
    #[must_use]
    pub fn new(service_epoch: UuidIdentity) -> Self {
        Self {
            service_epoch,
            last: Arc::default(),
        }
    }

    /// A number is used up once it was handed out, whatever becomes of its server.
    pub fn next_generation(&self) -> io::Result<CodexGeneration> {
        let last = self
            .last
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
                last.checked_add(1)
            })
            .map_err(|_| io::Error::other("generation exhausted"))?;
        Ok(CodexGeneration {
            service_epoch: self.service_epoch.clone(),
            generation: GenerationNumber::try_from(last + 1).map_err(io::Error::other)?,
        })
    }
}

#[cfg(test)]
#[path = "codex_generation_sequence_test.rs"]
mod tests;
