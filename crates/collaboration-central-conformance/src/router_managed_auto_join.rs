//! The same D136 checks on both production machine-link dispatchers.
use crate::{
    ConformanceResult as Result,
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, register, register_session},
};
use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkFrame, TypedCallResult, encode_central_egress,
    machine_workspaces_rpc::{
        MachineWorkspacesReply, ReadMachineWorkspaces, ReadMachineWorkspacesRpc,
    },
    session_lifecycle_rpc::{CheckSessionStartEligibilityRpc, RegisterFleetSessionRpc},
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::{
    CheckSessionStartEligibility, HarnessKind, OrganizationId, PresentedSessionSecret,
    RegisterFleetSessionReply as Reply, RegisterSessionRefusal as Refusal, RemoteSessionAccess,
    SessionCreator, SessionKind, SessionStartEligibility, SessionStartExecution, StartAuthority,
};
use fleet_rpc::Envelope;
use reqwest_websocket::WebSocket;

fn change(sql: &'static str, args: Vec<SqlValue>, rows: u64) -> GuardedStatement {
    GuardedStatement {
        statement: Statement { sql, args },
        expect: RowExpectation::Exactly(rows),
    }
}

pub async fn check_auto_join(
    socket: &mut WebSocket,
    org: &OrganizationId,
    machine: &str,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
) -> Result<()> {
    let mutate = async |statements: Vec<GuardedStatement>| -> Result<()> {
        let outcome = apply(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
        assert!(
            matches!(outcome, BatchOutcome::Applied { .. }),
            "{outcome:?}"
        );
        Ok(())
    };
    let parent_state = async || {
        read(Statement{sql:"SELECT secret_binding_state FROM actor_machine_sessions ORDER BY central_session_id",args:vec![]}).await
    };
    let (parent, secret) = register_session(socket, org, "d136-parent").await?;
    let before = parent_state().await?;
    assert_eq!(
        before.rows,
        vec![vec![SqlValue::Text("unconfirmed".into())]]
    );
    let other = "019f0000-0000-7000-8000-00000000ffff";
    let creator = SessionCreator::Session {
        session_id: parent.clone(),
        presented: PresentedSessionSecret::Secret { secret },
    };
    for kind in [
        SessionKind::Ordinary {},
        SessionKind::Delegate {
            parent: parent.clone(),
        },
    ] {
        let mut child = register("d136-denied")?;
        child.workspace_id = Some(other.parse()?);
        child.session_kind = kind;
        child.creator = creator.clone();
        assert_eq!(
            answer::<RegisterFleetSessionRpc>(
                call::<RegisterFleetSessionRpc>(socket, org, child).await?,
                org
            )
            .map_err(|error| format!("cross-workspace registration: {error}"))?,
            Reply::Refused {
                reason: Refusal::CrossWorkspaceDelegateDenied {}
            }
        );
        assert_eq!(parent_state().await?.rows, before.rows);
    }
    let check = CheckSessionStartEligibility {
        execution: SessionStartExecution::new(
            "019f0000-0000-7000-8000-00000000cc01".into(),
            "auto".into(),
            RemoteSessionAccess::WorkspaceWrite,
        )?,
        agent_program: HarnessKind::Claude,
        authority: StartAuthority::RouterOperator {},
        workspace_id: SESSION_WORKSPACE.parse()?,
    };
    for (role, eligible) in [("workspace_member", false), ("workspace_manager", true)] {
        mutate(vec![change(
            "UPDATE workspace_members SET role=? WHERE workspace_id=?",
            vec![
                SqlValue::Text(role.into()),
                SqlValue::Text(SESSION_WORKSPACE.into()),
            ],
            1,
        )])
        .await?;
        let answer_check = answer::<CheckSessionStartEligibilityRpc>(
            call::<CheckSessionStartEligibilityRpc>(socket, org, check.clone()).await?,
            org,
        )
        .map_err(|error| format!("eligibility for {role}: {error}"))?;
        if eligible {
            assert_eq!(
                answer_check,
                SessionStartEligibility::Eligible {
                    workspace_id: check.workspace_id.clone(),
                    binding: check.binding()?
                }
            );
        } else {
            assert_eq!(
                answer_check,
                SessionStartEligibility::Refused {
                    reason: Refusal::MachineOwnerNotMember {}
                }
            );
            assert_eq!(
                answer::<RegisterFleetSessionRpc>(
                    call::<RegisterFleetSessionRpc>(socket, org, register("d136-owner")?).await?,
                    org
                )
                .map_err(|error| format!("ineligible owner: {error}"))?,
                Reply::Refused {
                    reason: Refusal::MachineOwnerNotMember {}
                }
            );
        }
        assert_eq!(parent_state().await?.rows, before.rows);
    }
    let mut ordinary = register("d136-ordinary")?;
    ordinary.creator = creator;
    let registered = call::<RegisterFleetSessionRpc>(socket, org, ordinary).await?;
    assert!(matches!(
        answer::<RegisterFleetSessionRpc>(registered, org).map_err(|error| format!("ordinary registration: {error}"))?,
        Reply::Registered { central_session_id, address, .. }
            if central_session_id != parent && address.session_id.as_str() == "d136-ordinary"
    ));
    register_session(socket, org, "d136-owner")
        .await
        .map_err(|error| format!("eligible owner: {error}"))?;
    mutate(maximum_directory_batch(machine).statements).await?;
    let stored = read(Statement {
        sql: "SELECT name FROM directory_workspaces ORDER BY workspace_id",
        args: vec![],
    })
    .await?;
    assert_eq!(stored.rows.len(), 512);
    for row in &stored.rows {
        let [SqlValue::Text(name)] = row.as_slice() else {
            return Err("missing directory name".into());
        };
        assert_eq!(name.trim().len(), 256);
        assert_eq!(serde_json::to_vec(name)?.len(), 256 * 6 + 2);
    }
    let reply = answer::<ReadMachineWorkspacesRpc>(
        call::<ReadMachineWorkspacesRpc>(socket, org, ReadMachineWorkspaces {}).await?,
        org,
    )
    .map_err(|error| format!("maximum directory: {error}"))?;
    let MachineWorkspacesReply::Answered { workspaces } = &reply else {
        return Err("live directory refused".into());
    };
    assert_eq!(workspaces.len(), 512);
    assert_eq!(
        workspaces.last().map(|item| item.workspace_id.as_str()),
        Some(SESSION_WORKSPACE)
    );
    for (index, item) in workspaces.iter().take(511).enumerate() {
        assert_eq!(
            item.workspace_id.as_str(),
            format!("019f0000-0000-7000-8000-{:012x}", index + 1)
        );
        assert_eq!(item.name.as_str().len(), 256);
    }
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: "019f0000-0000-7000-8000-000000005301".parse()?,
        result: Box::new(TypedCallResult::Answered {
            reply: ReadMachineWorkspacesRpc::reply(Envelope {
                target: org.clone(),
                body: reply,
            }),
        }),
    });
    let (wire, oversized) = encode_central_egress(
        &frame,
        central_link_protocol::EgressReader::Mac(central_link_protocol::MacVocabulary::CURRENT),
    )?
    .into_parts();
    assert_eq!(oversized, None);
    assert!((512 * 256 * 6..=1_048_562).contains(&wire.len()));
    println!("D136 machine-link frame {} bytes", wire.len());
    Ok(())
}

/// Extend the single session workspace fixture to all 512 active allowances.
pub fn maximum_directory_batch(machine: &str) -> StatementBatch {
    // Each byte requires a six-byte JSON escape. Two non-whitespace controls
    // distinguish each name without reducing its encoded length.
    let text = |value: &str| SqlValue::Text(value.to_string());
    let suffix = "\u{1}".repeat(254);
    StatementBatch { statements: vec![
        change("UPDATE directory_workspaces SET name=? WHERE workspace_id=?",vec![text(&"\u{2}".repeat(256)),text(SESSION_WORKSPACE)],1),
        change("WITH RECURSIVE seq(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM seq WHERE i<510)
            INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at)
            SELECT printf('019f0000-0000-7000-8000-%012x',i+1),
            char(CASE WHEN i/25 < 7 THEN i/25+1 ELSE i/25+7 END,CASE WHEN i%25 < 7 THEN i%25+1 ELSE i%25+7 END)||?,
            'active','2030-03-17T17:46:40.000Z','2030-03-17T17:46:40.000Z' FROM seq",vec![text(&suffix)],511),
        change("INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at)
            SELECT workspace_id,?,workspace_id,'active','d136','automatic',created_at,updated_at FROM directory_workspaces WHERE workspace_id<>?",vec![text(machine),text(SESSION_WORKSPACE)],511),
    ], alarm: AlarmUpdate::Unchanged }
}
