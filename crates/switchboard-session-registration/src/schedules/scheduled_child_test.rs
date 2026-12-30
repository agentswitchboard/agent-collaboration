//! Exercise the machine-link grant, persisted parent and actual child registration.
//! Only the Central reply lane and provider turn are fixtures here.
use super::*;
use crate::registration_fixture::{
    CHILD_ID, OTHER_ID, PARENT_ID, RegistrationFixture, WORKSPACE_ID, parent, session_ref,
};
use central_link_protocol::{CentralCall, CentralCallReply, schedule_rpc::RunSummaryText};
use fleet_identity_protocol::{
    RegisterFleetSessionReply, SessionCreateGrant, SessionCreator, SessionKind, SessionSecret,
    SessionStartEligibility, StartAuthority,
};
use fleet_rpc::Envelope;
use std::sync::Mutex;
use switchboard_session_store_contracts::{ProviderSessionRecord, ProviderSessionResumeInputs};
use tokio_util::sync::CancellationToken;

struct PromptChild;
impl ScheduleRunExecutionPort for PromptChild {
    fn execute<'a>(
        &'a self,
        start: StartScheduleRun,
        reporter: &'a dyn ScheduleRunReporter,
    ) -> ScheduleRunFuture<'a> {
        Box::pin(async move {
            assert!(start.fresh_launch.is_none());
            assert_eq!(start.session_id.as_str(), "nightly-child");
            assert_eq!(start.frozen_instruction.as_str(), "only the frozen text");
            assert!(reporter.captures_summary());
            reporter.observe_target("claude-local".into(), Some("turn-1".into()));
            reporter
                .report(Outcome::TurnAccepted {
                    run_session_id: None,
                    accepted_at: start.due_at,
                })
                .await;
            reporter
                .report(Outcome::TurnFinished {
                    run_session_id: None,
                    run_summary: Some(RunSummaryText::from_turn(&format!(
                        "done\u{0000}{}",
                        "✔".repeat(2000)
                    ))),
                })
                .await;
        })
    }
}
#[derive(Default)]
struct Reports {
    outcomes: Mutex<Vec<Outcome>>,
    child: OnceLock<String>,
}
impl ScheduleRunReporter for Reports {
    fn observe_child(&self, id: &str) {
        self.child.set(id.to_owned()).unwrap()
    }
    fn report(&self, outcome: Outcome) -> ScheduleRunFuture<'_> {
        self.outcomes.lock().unwrap().push(outcome);
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test]
async fn scheduled_child_uses_only_the_grant_and_registers_before_prompting() {
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    fixture.record_registered_parent(&registrar).await;
    let lookup = registrar.clone();
    let launch = registrar.clone();
    let create = crate::remote_create_executor(
        Arc::new(move |program| {
            assert_eq!(program, HarnessKind::Claude);
            Some(crate::RemoteCreateRuntimeTarget {
                registrar: lookup.clone(),
                endpoint: parent().endpoint,
            })
        }),
        Arc::new(move |admitted| {
            let launch = launch.clone();
            Box::pin(async move {
                let (request, prepared) = launch.prepare_start(admitted).await.unwrap();
                assert!(prepared.is_central_grant());
                assert!(request.full_access_approval_id.is_none());
                assert_eq!(
                    request.settings.as_ref().unwrap().mode.as_deref(),
                    Some("auto")
                );
                assert_eq!(
                    request.requested_policy.access,
                    collaboration_protocol::RouterAccess::WorkspaceWrite
                );
                assert_eq!(
                    String::from(request.working_directory.clone()),
                    "/fixture/project"
                );
                let child = session_ref("nightly-child");
                let opening =
                    prepared.with_record(move |target, updated_at_ms| ProviderSessionRecord {
                        target,
                        updated_at_ms,
                        working_directory: request.working_directory,
                        requested_policy: request.requested_policy,
                        created_by: request.created_by,
                        approver: request.approver,
                        resume: ProviderSessionResumeInputs::default(),
                        desired_state: Default::default(),
                        antigravity_account_id: None,
                    });
                opening
                    .register_opening(child.clone(), &CancellationToken::new())
                    .await
                    .unwrap();
                Ok(child)
            })
        }),
    );
    let executor = ScheduledChildExecutor {
        create,
        prompt: Arc::new(PromptChild),
        registration: Arc::new(OnceLock::from(registrar.clone())),
        service: parent().endpoint.service_id,
    };
    let link = fixture.link();
    let enrollment = link.enrollment();
    let mut start:StartScheduleRun=serde_json::from_value(serde_json::json!({"runId":OTHER_ID,"scheduleId":CHILD_ID,"attempt":0,"dueAt":"2030-03-17T17:45:00Z","machineId":enrollment.machine_id,"sessionId":"lead","frozenInstruction":"only the frozen text","runTimeoutSeconds":300,"openIfUnloaded":true})).unwrap();
    let grant = SessionCreateGrant::from_bytes(&[55; 32]);
    start.fresh_launch = Some(Box::new(StartFreshSessionRun {
        endpoint_id: "claude-local".into(),
        working_directory: None,
        model: None,
        effort: None,
        workspace_id: WORKSPACE_ID.parse().unwrap(),
        parent_central_session_id: PARENT_ID.parse().unwrap(),
        create_grant: grant.clone(),
        launch_operation_id: OTHER_ID.to_owned().try_into().unwrap(),
        organization_id: enrollment.organization_id.clone(),
        enrollment_id: enrollment.enrollment_id.clone(),
    }));
    let reports = Reports::default();
    fixture.drive(executor.execute(start,&reports),|call|{
 if let CentralCall::CheckSessionStartEligibility(request)=call{
 assert!(matches!(&request.body.authority,StartAuthority::ParentGrant{grant:proof,parent} if *proof==grant && parent.as_str()==PARENT_ID));
 return CentralCallReply::CheckSessionStartEligibility(Envelope{target:request.target.clone(),body:SessionStartEligibility::Eligible{workspace_id:WORKSPACE_ID.parse().unwrap(),binding:request.body.binding().unwrap()}})
 }
 let CentralCall::RegisterFleetSession(request)=call else{panic!("unexpected registration step")};
 assert!(matches!(&request.body.session_kind,SessionKind::Delegate{parent} if parent.as_str()==PARENT_ID));
 assert!(matches!(&request.body.creator,SessionCreator::CentralGrant{grant:proof,execution} if *proof==grant && execution.operation_id.as_str()==OTHER_ID));
 CentralCallReply::RegisterFleetSession(Envelope{target:request.target.clone(),body:RegisterFleetSessionReply::Registered{central_session_id:CHILD_ID.parse().unwrap(),address:workspace_ids::SessionRef{machine_id:enrollment.machine_id.clone(),session_id:"nightly-child".parse().unwrap()},secret:SessionSecret::from_bytes(&[0x54;32])}})
 }).await;
    assert_eq!(
        registrar
            .registered_central_session_id(&session_ref("nightly-child"))
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        CHILD_ID
    );
    assert_eq!(reports.child.get().unwrap(), "nightly-child");
    let events = reports.outcomes.lock().unwrap();
    assert!(
        matches!(events.as_slice(),[Outcome::TurnAccepted{..},Outcome::TurnFinished{run_session_id:Some(id),run_summary:Some(text)}] if id.as_str()=="nightly-child" && text.as_str().starts_with("done✔") && text.as_str().len()==4096)
    );
}
