use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use collaboration_protocol::{SessionRef, UuidIdentity};

use tokio_util::sync::CancellationToken;

use super::{
    BearerAdoption, BearerFileRefusal, BearerlessCallsEnded, InteractiveAdmissionInput,
    InteractiveAdmissionRefusal, InteractiveSessionAdmissionService, InteractiveSessionBearers,
};

const WORKSPACE: &str = "019f0000-0000-7000-8000-000000000701";

/// Records every call so a test can prove a refused admission touched no bearer state.
#[derive(Default)]
pub(crate) struct RecordingBearers(Mutex<Vec<String>>);

impl RecordingBearers {
    pub(crate) fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

impl InteractiveSessionBearers for RecordingBearers {
    fn require_bearer(&self, session: &SessionRef) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("require {session:?}"));
        true
    }

    fn bearerless_calls_ended<'call>(
        &'call self,
        session: &'call SessionRef,
    ) -> BearerlessCallsEnded<'call> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("drain {session:?}"));
        Box::pin(std::future::ready(()))
    }

    fn release_bearer_requirement(&self, session: &SessionRef) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("release {session:?}"));
    }

    fn issue(&self, session: &SessionRef) -> Result<PathBuf, BearerFileRefusal> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("issue {session:?}"));
        Ok(PathBuf::from("/unused"))
    }

    fn adopt(&self, session: &SessionRef) -> Result<BearerAdoption, BearerFileRefusal> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("adopt {session:?}"));
        Ok(BearerAdoption::Missing)
    }

    fn believe(&self, session: &SessionRef) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("believe {session:?}"));
    }

    fn believe_only(&self, sessions: Vec<SessionRef>) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("believe only {sessions:?}"));
    }
}

fn service(bearers: Arc<RecordingBearers>) -> InteractiveSessionAdmissionService {
    InteractiveSessionAdmissionService::new(
        Arc::new(OnceLock::new()),
        bearers,
        UuidIdentity::try_from("01960000-0000-7000-8000-000000000001".to_owned()).unwrap(),
        CancellationToken::new(),
    )
}

fn input(session_id: &str, workspace_id: &str, harness: Option<&str>) -> InteractiveAdmissionInput {
    InteractiveAdmissionInput {
        session_id: session_id.to_owned(),
        workspace_id: workspace_id.to_owned(),
        harness: harness.map(str::to_owned),
        approval_id: None,
    }
}

#[tokio::test]
async fn malformed_requests_are_refused_before_any_bearer_or_credential_work() {
    let bearers = Arc::new(RecordingBearers::default());
    let admission = service(bearers.clone());

    for (request, expected) in [
        (
            input("chat-1", "not-a-workspace", Some("claude")),
            "workspace",
        ),
        (input("chat-1", WORKSPACE, None), "harness required"),
        (
            input("chat-1", WORKSPACE, Some("gemini")),
            "unknown harness",
        ),
        (input("", WORKSPACE, Some("claude")), "session"),
        (
            InteractiveAdmissionInput {
                approval_id: Some("not-an-approval".to_owned()),
                ..input("chat-1", WORKSPACE, Some("claude"))
            },
            "approval",
        ),
    ] {
        let refused = admission.admit(request).await.unwrap_err();
        let matched = match expected {
            "workspace" => matches!(refused, InteractiveAdmissionRefusal::InvalidWorkspaceId(_)),
            "approval" => matches!(refused, InteractiveAdmissionRefusal::InvalidApprovalId(_)),
            "harness required" => matches!(refused, InteractiveAdmissionRefusal::HarnessRequired),
            "unknown harness" => matches!(refused, InteractiveAdmissionRefusal::UnknownHarness(_)),
            _ => matches!(refused, InteractiveAdmissionRefusal::InvalidSessionId(_)),
        };
        assert!(matched, "{expected}: {refused}");
    }
    assert!(bearers.calls().is_empty());
}

#[tokio::test]
async fn a_host_without_its_credentials_store_refuses_admission_and_reloads_nothing() {
    let bearers = Arc::new(RecordingBearers::default());
    let admission = service(bearers.clone());

    let refused = admission
        .admit(input("chat-1", WORKSPACE, Some("cursor")))
        .await
        .unwrap_err();
    let reloaded = admission.reload_bearers().await.unwrap();

    assert!(matches!(refused, InteractiveAdmissionRefusal::NotReady));
    assert_eq!((reloaded.rebound, reloaded.missing), (0, 0));
    assert!(reloaded.refused.is_empty());
    assert!(bearers.calls().is_empty());
}
