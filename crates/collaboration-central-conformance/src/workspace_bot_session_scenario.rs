//! Verifies that a registered bot and its active internal session lack Mac session authority.
use central_link_protocol::{SessionRequestProof, session_lifecycle_rpc::RegisterFleetSessionRpc};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::{OrganizationId, RegisterFleetSessionReply};
use reqwest_websocket::WebSocket;
use workspace_ids::{BotSessionId, MachineId, SessionRef, WorkspaceBotId, WorkspaceId};
use workspace_model::{
    RefusalReason, Timestamp,
    central_mail::{CentralMailRefusal, CentralMailResult},
};

use crate::{
    ConformanceResult as Result,
    session_admission_scenarios::{send_request, write},
    session_link_scenarios::{answer, call, register},
};

pub async fn check_bot_ids_on_machine_link(
    socket: &mut WebSocket,
    (organization, machine, workspace): (&OrganizationId, MachineId, WorkspaceId),
    (bot, internal): (&WorkspaceBotId, &BotSessionId),
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
) -> Result<()> {
    let text = |value: &str| SqlValue::Text(value.to_owned());
    assert!(matches!(
        apply(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: crate::REPLACE_FIXTURE_ALLOWANCES_SQL,
                    args: vec![
                        text(&serde_json::to_string(&[&workspace])?),
                        text(machine.as_str()),
                    ],
                },
                expect: RowExpectation::Any,
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?,
        BatchOutcome::Applied { .. }
    ));
    let mut registration = register("bot-isolation-live-mac-session")?;
    registration.workspace_id = Some(workspace);
    let registered = call::<RegisterFleetSessionRpc>(socket, organization, registration).await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
        ..
    } = answer::<RegisterFleetSessionRpc>(registered, organization)?
    else {
        return Err("fixture Mac caller failed to register".into());
    };
    assert_eq!(address.machine_id, machine);
    let proof = SessionRequestProof {
        central_session_id,
        secret,
    };

    let storage = || Statement {
        sql: "SELECT (SELECT COUNT(*) FROM actor_workspace_bots WHERE bot_id=?1), (SELECT COUNT(*) FROM workspace_bot_internal_sessions WHERE bot_session_id=?2 AND bot_id=?1 AND session_state='active'), (SELECT COUNT(*) FROM actor_machine_sessions WHERE central_session_id IN (?1,?2) OR current_agent_session_id IN (?1,?2) OR launch_agent_session_id IN (?1,?2)), (SELECT COUNT(*) FROM sqlite_schema WHERE name='access_actor_identities'), (SELECT COUNT(*) FROM mail_messages), (SELECT COUNT(*) FROM runtime_request_log)",
        args: vec![text(bot.as_str()), text(internal.as_str())],
    };
    let baseline = read(storage()).await?;
    let [row] = baseline.rows.as_slice() else {
        return Err("bot isolation must read one count row".into());
    };
    let one = SqlValue::Integer(1_i64.try_into()?);
    let zero = SqlValue::Integer(0_i64.try_into()?);
    assert_eq!(
        row.get(..4),
        Some([one.clone(), one, zero.clone(), zero].as_slice()),
    );
    let now = Timestamp::from_timestamp(crate::signin_fixtures::NOW_SECONDS, 0)
        .ok_or("fixture time outside range")?;
    for (key, id) in [(0xe9b0, bot.as_str()), (0xe9b4, internal.as_str())] {
        let alias = SessionRef {
            machine_id: machine.clone(),
            session_id: id.parse()?,
        };
        let alias_proof = SessionRequestProof {
            central_session_id: id.parse()?,
            secret: proof.secret.clone(),
        };
        assert_eq!(
            write(
                socket,
                key,
                &alias,
                Some(&alias_proof),
                &send_request(key + 1, &address, now)?
            )
            .await?,
            CentralMailResult::Refused(CentralMailRefusal::Workspace(RefusalReason::NoSuchSession)),
        );
        assert_eq!(
            write(
                socket,
                key + 2,
                &address,
                Some(&proof),
                &send_request(key + 3, &alias, now)?
            )
            .await?,
            CentralMailResult::Refused(CentralMailRefusal::UnknownSession { target: alias }),
        );
        assert_eq!(read(storage()).await?, baseline);
    }
    Ok(())
}
