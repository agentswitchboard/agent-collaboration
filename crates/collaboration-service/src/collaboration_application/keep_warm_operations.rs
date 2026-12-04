#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Typed D99 prompt-cache keep-warm operations exposed by `CollaborationApplication`.
use std::sync::Arc;

use switchboard_coordination_ports::keep_warm_tools::{
    KeepWarmAnswer, KeepWarmClearArguments, KeepWarmCoordinationPort, KeepWarmEffectiveArguments,
    KeepWarmListArguments, KeepWarmRequest, KeepWarmSetArguments, KeepWarmToolRefusal,
};

/// D99 keep-warm operations, configured by the Host when Central is wired.
#[derive(Clone, Default)]
pub struct KeepWarmOperations(Option<Arc<dyn KeepWarmCoordinationPort>>);

impl KeepWarmOperations {
    #[must_use]
    pub fn new(port: Arc<dyn KeepWarmCoordinationPort>) -> Self {
        Self(Some(port))
    }

    pub async fn set(
        &self,
        arguments: KeepWarmSetArguments,
    ) -> Result<KeepWarmAnswer, KeepWarmToolRefusal> {
        let request = arguments.into_request()?;
        self.run(request).await
    }

    pub async fn clear(
        &self,
        arguments: KeepWarmClearArguments,
    ) -> Result<KeepWarmAnswer, KeepWarmToolRefusal> {
        let request = arguments.into_request()?;
        self.run(request).await
    }

    pub async fn list(
        &self,
        arguments: KeepWarmListArguments,
    ) -> Result<KeepWarmAnswer, KeepWarmToolRefusal> {
        let request = arguments.into_request()?;
        self.run(request).await
    }

    pub async fn effective(
        &self,
        arguments: KeepWarmEffectiveArguments,
    ) -> Result<KeepWarmAnswer, KeepWarmToolRefusal> {
        self.run(arguments.into_request()).await
    }

    async fn run(&self, request: KeepWarmRequest) -> Result<KeepWarmAnswer, KeepWarmToolRefusal> {
        let port = self
            .0
            .as_ref()
            .ok_or(KeepWarmToolRefusal::NoCentralLink {})?;
        port.run(request).await
    }
}
