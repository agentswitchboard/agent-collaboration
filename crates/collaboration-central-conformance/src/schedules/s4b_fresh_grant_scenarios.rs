//! A real machine-link receiver spends the grant after acknowledging the start.
use super::{
    ArmedAlarmFixture, Caller, DataFrame, LinkFrame, MacCallKind, Result, ScheduleErrorCode,
    ScheduleRunOutcome, ScheduleRunReportResult, WebSocket, announce_mac_calls, answer, call,
    create, heartbeat, json, next_due, receive_frame, renew, require_created, require_failure,
    run_scenarios::start_at_with_admission, utc,
};
use central_link_protocol::{
    schedule_rpc::{RunSummaryText, StartScheduleRunAdmission as Admission},
    session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc},
};
use fleet_identity_protocol::{
    HarnessKind, RegisterFleetSession, RegisterFleetSessionReply as Registered, RegisterMode,
    RemoteSessionAccess, SessionCreator, SessionKind, SessionStartExecution,
};

pub async fn fresh_session_grants(
    fixture: &impl ArmedAlarmFixture,
    mut socket: WebSocket,
) -> Result<()> {
    if !matches!(
        receive_frame(&mut socket).await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ) {
        return Err("missing Welcome".into());
    }
    announce_mac_calls(&mut socket, vec![MacCallKind::StartScheduleRun]).await?;
    let parent = Caller::register(fixture, &mut socket, "fresh-parent").await?;
    let other = Caller::register(fixture, &mut socket, "fresh-other").await?;
    heartbeat(&mut socket).await?;
    for (index, fence) in [(0u16, false), (1, true)] {
        let due = next_due(fixture);
        let mut command = create(
            &parent.address,
            json!({"kind":"at","at":utc(due)?}),
            "existingSession",
            900,
            0xba00 + index,
        );
        let fields = command.as_object_mut().ok_or("create fields")?;
        fields.insert("runSessionMode".into(), json!("freshSessionPerRun"));
        fields.insert(
            "freshLaunch".into(),
            json!({"endpointId":"claude-local","workingDirectory":"/tmp"}),
        );
        if !fence {
            let mut denied = command.clone();
            denied
                .as_object_mut()
                .ok_or("create fields")?
                .insert("operationId".into(), json!(super::operation_id(0xba09)));
            require_failure(
                other.command(&mut socket, denied).await?,
                ScheduleErrorCode::UnauthorizedActor,
            )?;
        }
        require_created(parent.command(&mut socket, command).await?)?;
        let first = start_at_with_admission(
            fixture,
            &mut socket,
            due,
            if fence {
                Admission::Accepted
            } else {
                Admission::CapacityFull
            },
        )
        .await?;
        let start = if fence {
            first
        } else {
            renew(&mut socket, fixture.refresh().await?).await?;
            let retry =
                start_at_with_admission(fixture, &mut socket, due + 300, Admission::Accepted)
                    .await?;
            let old = first.fresh_launch.as_ref().ok_or("missing first grant")?;
            let new = retry.fresh_launch.as_ref().ok_or("missing retry grant")?;
            if retry.run_id != first.run_id
                || retry.attempt.get() != 1
                || new.launch_operation_id == old.launch_operation_id
                || new.create_grant == old.create_grant
            {
                return Err("retry reused the first launch".into());
            }
            retry
        };
        let fresh = start.fresh_launch.as_ref().ok_or("no delegate grant")?;
        if fresh.parent_central_session_id != parent.session_id
            || start.session_id != parent.address.session_id
        {
            return Err("wrong anchor".into());
        }
        if fence {
            let ended = call::<EndFleetSessionRpc>(
                &mut socket,
                &parent.organization,
                crate::session_link_scenarios::end(parent.session_id.clone()),
            )
            .await?;
            answer::<EndFleetSessionRpc>(ended, &parent.organization)?;
        }
        let execution = SessionStartExecution::new(
            fresh.launch_operation_id.as_str().to_owned(),
            "auto".into(),
            RemoteSessionAccess::WorkspaceWrite,
        )?;
        let register = |name: &str| -> Result<RegisterFleetSession> {
            Ok(RegisterFleetSession {
                agent_session_id: name.parse()?,
                workspace_id: Some(fresh.workspace_id.clone()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Delegate {
                    parent: parent.session_id.clone(),
                },
                creator: SessionCreator::CentralGrant {
                    execution: execution.clone(),
                    grant: fresh.create_grant.clone(),
                },
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            })
        };
        let request = register(if fence { "fenced-child" } else { "fresh-child" })?;
        let child = request.agent_session_id.clone();
        let response =
            call::<RegisterFleetSessionRpc>(&mut socket, &parent.organization, request).await?;
        let answer_value = answer::<RegisterFleetSessionRpc>(response, &parent.organization)?;
        if fence {
            if !matches!(answer_value, Registered::SessionEnded {}) {
                return Err("ended parent did not fence its pending grant".into());
            }
            continue;
        }
        if !matches!(answer_value, Registered::Registered { .. }) {
            return Err("fresh registration was refused".into());
        }
        let replay = call::<RegisterFleetSessionRpc>(
            &mut socket,
            &parent.organization,
            register("replayed-child")?,
        )
        .await?;
        if !matches!(
            answer::<RegisterFleetSessionRpc>(replay, &parent.organization)?,
            Registered::WrongSecret {}
        ) {
            return Err("grant used twice".into());
        }
        for outcome in [
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: Some(child.clone()),
                accepted_at: utc(fixture.now_seconds())?,
            },
            ScheduleRunOutcome::TurnFinished {
                run_session_id: Some(child.clone()),
                run_summary: Some(RunSummaryText::from_turn("done ✔")),
            },
        ] {
            if parent.report(&mut socket, &start, outcome).await?
                != (ScheduleRunReportResult::Recorded {})
            {
                return Err("fresh report was not recorded".into());
            }
        }
        let row = parent.run(&mut socket, &start.run_id).await?;
        if row.run_session_id() != Some(&child)
            || row.run_summary().map(RunSummaryText::as_str) != Some("done ✔")
        {
            return Err("child result missing from run log".into());
        }
        renew(&mut socket, fixture.refresh().await?).await?;
    }
    Ok(())
}
