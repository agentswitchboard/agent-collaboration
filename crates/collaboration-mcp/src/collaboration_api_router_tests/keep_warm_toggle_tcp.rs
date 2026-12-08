//! A session's own keep-warm toggle on the model-facing loopback TCP listener:
//! not owner-socket-only, it is admitted for the calling session, reaches the
//! keep-warm port as that caller with its normalized model, and returns the
//! port's answer whole.
use super::{private_directory, structured};
use crate::api_test_harness::{ServedApi, api_config, test_identity};
use collaboration_service::collaboration_application::{
    keep_warm_operations::KeepWarmOperations, message_operations::MessageCallerAdmission,
};
use serde_json::json;
use std::sync::{Arc, Mutex};
use switchboard_coordination_ports::{
    approval_tools::SessionRef,
    keep_warm_tools::{
        AdmittedLocalSession, CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer,
        KeepWarmCoordinationPort, KeepWarmModelWire, KeepWarmOperationFuture, KeepWarmPolicyWire,
        KeepWarmRequest, KeepWarmSourceWire, KeepWarmSubjectView, OrganizationId, SessionId,
    },
    message_tools::MessageOperationFuture,
};

const MACHINE: &str = "019f0000-0000-7000-8000-000000000007";
const CENTRAL_SESSION: &str = "019f0000-0000-7000-8000-000000000011";

/// Admits whichever local session the call names and records what reached
/// the keep-warm port, and as whom.
#[derive(Default)]
struct ToggleUnit {
    reached: Mutex<Vec<(String, KeepWarmRequest)>>,
}

impl MessageCallerAdmission for ToggleUnit {
    fn admit(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedLocalSession> {
        let session_id = reported.expect("the caller names its session");
        Box::pin(std::future::ready(Ok(
            AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
                machine_id: MACHINE.parse().expect("machine"),
                session_id,
            }),
        )))
    }
}

impl KeepWarmCoordinationPort for ToggleUnit {
    fn run<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request: KeepWarmRequest,
    ) -> KeepWarmOperationFuture<'call, KeepWarmAnswer> {
        self.reached.lock().expect("record").push((
            caller.address().session_id.as_str().to_owned(),
            request.clone(),
        ));
        let KeepWarmRequest::SetSessionToggle { enabled, model } = request else {
            panic!("only the toggle reaches this port: {request:?}");
        };
        let session_id: CentralSessionId = CENTRAL_SESSION.parse().expect("central session");
        Box::pin(std::future::ready(Ok(KeepWarmAnswer::SessionToggle {
            session_id: session_id.clone(),
            enabled,
            effective: EffectiveKeepWarmView {
                subject: KeepWarmSubjectView {
                    organization_id: OrganizationId::try_from(
                        "019f0000-0000-7000-8000-000000000012".to_owned(),
                    )
                    .expect("org"),
                    workspace_id: "019f0000-0000-7000-8000-000000000013"
                        .parse()
                        .expect("workspace"),
                    machine_id: MACHINE.parse().expect("machine"),
                    session_id,
                    harness: HarnessKind::Cursor,
                    model,
                },
                policy: KeepWarmPolicyWire::Disabled {},
                source: KeepWarmSourceWire::SessionToggleOff {
                    inherited_every_minutes: 20,
                    inherited_for_hours: 2,
                },
                session_toggle_enabled: enabled,
            },
        })))
    }
}

#[tokio::test]
async fn a_session_toggles_itself_over_tcp_and_reaches_the_port_as_itself() {
    // Arrange
    let directory = private_directory();
    let unit = Arc::new(ToggleUnit::default());
    let application = test_identity()
        .build()
        .with_keep_warm(KeepWarmOperations::new(unit.clone(), unit.clone()));
    let tcp = ServedApi::tcp(&api_config(application, directory.path())).await;

    // Act
    let reply = tcp
        .call_tool(
            "keep_warm_toggle",
            json!({"callerSessionId": "toggling-session", "enabled": false, "model": " GPT-5 "}),
        )
        .await;

    // Assert: a returned answer, carrying what the port answered.
    assert_eq!(reply.is_error, Some(false), "{:?}", structured(&reply));
    let value = structured(&reply);
    assert_eq!(value["kind"], json!("returned"), "{value}");
    assert_eq!(value["value"]["sessionId"], json!(CENTRAL_SESSION));
    assert_eq!(value["value"]["enabled"], json!(false));
    assert_eq!(
        value["value"]["effective"]["source"],
        json!({"kind": "sessionToggleOff", "inheritedEveryMinutes": 20, "inheritedForHours": 2})
    );
    assert_eq!(
        unit.reached.lock().expect("record").as_slice(),
        [(
            "toggling-session".to_owned(),
            KeepWarmRequest::SetSessionToggle {
                enabled: false,
                model: KeepWarmModelWire::normalize("gpt-5").ok(),
            },
        )],
        "admitted as the calling session, with its normalized model"
    );

    tcp.stop().await;
}
