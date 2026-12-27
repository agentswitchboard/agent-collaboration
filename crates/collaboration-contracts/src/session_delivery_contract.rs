//! The feature-facing delivery seam and the route-facing client contract.
use agent_automation::RouteEffectEvidence;
use collaboration_protocol::{
    CodexGeneration, DeliveryReceipt, DeliveryRejection, MessageDelivery, PushId,
    SessionReachability, SessionRef,
};
use serde::{Deserialize, Serialize};
use std::{future::Future, pin::Pin, sync::Arc};

pub type DeliveryFuture<'a, TValue> =
    Pin<Box<dyn Future<Output = Result<TValue, DeliveryContractError>> + Send + 'a>>;

pub const NOT_LOADED_REASON: &str = "notLoaded";

#[derive(Debug, thiserror::Error)]
pub enum DeliveryContractError {
    #[error("delivery evidence could not be recorded")]
    EvidencePersistence,
    #[error("stored delivery evidence is invalid")]
    InvalidEvidence,
    #[error("delivery client operation failed")]
    ClientOperation,
}

/// Layer-0 contract introduced before all existing callers move to prepared pushes.
pub mod layer_zero {
    use super::{DeliveryPrecondition, LoadPolicy};
    use agent_automation::AttemptId;
    use collaboration_protocol::{
        DeliveryCorrelationId, MessageDelivery, MessageText, PushId, SessionRef,
    };

    #[derive(Clone, Debug)]
    pub struct PreparedPush {
        pub push_id: PushId,
        pub line: MessageText,
        pub load_policy: LoadPolicy,
    }

    #[derive(Clone, Debug)]
    pub struct DeliveryRequest {
        pub payload: PreparedPush,
        pub target: SessionRef,
        pub mode: MessageDelivery,
        pub precondition: DeliveryPrecondition,
        pub correlation: DeliveryCorrelationId,
        pub attempt: AttemptId,
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RoutePresence {
    NotMine,
    /// The route serves this endpoint, was reached, and reported that it holds no such session
    /// (for example, Codex `thread/read` answered `thread not loaded` / `Missing`).
    NotFound {
        reason: String,
    },
    Running,
    Wakeable,
    /// The route knows this session and cannot start it, such as a Claude Code terminal
    /// that isn't open: mail to it fails rather than waits.
    NotRunning,
    LiveElsewhere {
        detail: Option<String>,
    },
    Unreachable {
        reason: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TargetPresence {
    Running,
    Wakeable,
    /// No route runs or can load the session, and its own route cannot start it.
    NotRunning,
    Unreachable {
        reason: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadPolicy {
    MayLoad,
    LoadedOnly,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DeliveryPrecondition {
    Unpinned,
    EndpointGeneration { expected: CodexGeneration },
}

pub struct AttemptReconciliationContext {
    pub target: SessionRef,
    pub prepared_push_id: PushId,
    pub mode: MessageDelivery,
    pub recorded: RouteEffectEvidence<SessionRef, CodexGeneration>,
}

pub enum AttemptReconciliation {
    Accepted(Box<DeliveryReceipt>),
    KnownNotSubmitted,
    StillUnknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteUnavailableReason {
    pub reason: String,
    pub fix: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RouteClaim {
    NotMine,
    Holds,
    CanLoad,
    /// The route selected this target but has a typed terminal rejection before dispatch.
    Rejected {
        rejection: DeliveryRejection,
    },
    LiveElsewhere {
        writable: bool,
        detail: Option<String>,
    },
    Unavailable {
        reason: RouteUnavailableReason,
        retryable: bool,
    },
}

pub trait AttemptEvidenceSink: Send + Sync {
    fn record(
        &self,
        evidence: RouteEffectEvidence<SessionRef, CodexGeneration>,
    ) -> DeliveryFuture<'_, ()>;

    /// An owned writer for evidence offered after a queue receipt returns.
    fn retain_queued_dispatch(&self) -> Option<Arc<dyn AttemptEvidenceSink>> {
        None
    }
}

/// Direct and transient messages have no durable attempt record to update.
pub struct UnstoredAttemptEvidenceSink;

impl AttemptEvidenceSink for UnstoredAttemptEvidenceSink {
    fn retain_queued_dispatch(&self) -> Option<Arc<dyn AttemptEvidenceSink>> {
        Some(Arc::new(Self))
    }

    fn record(
        &self,
        _: RouteEffectEvidence<SessionRef, CodexGeneration>,
    ) -> DeliveryFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

pub trait SessionMessageDelivery: Send + Sync {
    /// Reports whether the route serving this target can accept the requested mode.
    /// Implementations without route-specific mode constraints accept it by default.
    fn supports_delivery_mode(&self, _target: &SessionRef, _mode: MessageDelivery) -> bool {
        true
    }

    fn deliver<'a>(
        &'a self,
        request: layer_zero::DeliveryRequest,
        evidence: &'a dyn AttemptEvidenceSink,
    ) -> DeliveryFuture<'a, crate::NativeDeliveryResult>;

    fn reconcile_attempt(
        &self,
        context: AttemptReconciliationContext,
    ) -> DeliveryFuture<'_, AttemptReconciliation>;
}

pub trait TargetPresenceProbe: Send + Sync {
    fn presence(&self, target: &SessionRef) -> DeliveryFuture<'_, TargetPresence>;
}

pub trait SessionDeliveryRoute: Send + Sync {
    fn reachability(&self) -> SessionReachability;
    /// Returns false only when this route serves the target and rejects the mode.
    fn supports_delivery_mode(&self, _target: &SessionRef, _mode: MessageDelivery) -> bool {
        true
    }
    fn claim(&self, target: &SessionRef) -> DeliveryFuture<'_, crate::NativeRouteClaim>;
    fn presence(&self, target: &SessionRef) -> DeliveryFuture<'_, RoutePresence>;
    fn deliver<'a>(
        &'a self,
        request: layer_zero::DeliveryRequest,
        evidence: &'a dyn AttemptEvidenceSink,
    ) -> DeliveryFuture<'a, crate::NativeDeliveryResult>;
    fn reconcile_attempt(
        &self,
        context: AttemptReconciliationContext,
    ) -> DeliveryFuture<'_, AttemptReconciliation>;
}
