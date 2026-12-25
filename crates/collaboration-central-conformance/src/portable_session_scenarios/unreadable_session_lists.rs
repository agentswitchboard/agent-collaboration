//! One damaged and one incomplete row per projection, through both real links.
use super::super::{
    PortableSessionFixture, call_central, install_owner_and_member_floors, owner_with_fresh_2fa,
    register_ordinary, text,
};
use crate::ConformanceResult as Result;
use central_link_protocol::{
    CentralLinkRpc, TypedCallResult, session_lifecycle_rpc::EndedSessionsSinceRpc,
};
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use fleet_identity_protocol::EndedSessionsSince;
use workspace_ids::CentralSessionId;

pub async fn run_unreadable_session_lists(
    fixture: &impl PortableSessionFixture,
) -> Result<[CentralSessionId; 2]> {
    let org = fixture.organization_id()?;
    let workspace = fixture.workspace_id()?;
    let machine = fixture.machine_a()?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut person = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let mut link = fixture.connect_machine(&machine.bearer, &[]).await?;
    let mut ids = Vec::new();
    for n in 0..4 {
        let registered = register_ordinary(
            &mut link,
            &org,
            &workspace,
            &machine,
            &format!("mixed-list-{n}"),
            0x6200 + n,
        )
        .await?;
        ids.push(registered.central_session_id);
    }
    let [first, damaged, incomplete, last] = ids.as_slice() else {
        return Err("expected four inventory rows".into());
    };
    // Reverse registration order relative to settlement order. Limit 2
    // forces both readers to refill after fetching the first three rows.
    let statements = ids.iter().enumerate().map(|(index, id)| GuardedStatement {
        statement: Statement {
            sql: "UPDATE actor_machine_sessions SET registered_at=?,session_state='ended',settled_at=?,settled_cause='ended_for_good',agent_program=? WHERE central_session_id=?",
            args: vec![
                text(&format!("2026-01-01T00:00:0{index}.000Z")),
                if id == incomplete { SqlValue::Null } else { text(&format!("2026-01-02T00:00:0{index}.000Z")) },
                text(if id == damaged { "invalid-program" } else { "codex" }),
                text(id.as_str()),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }).collect();
    fixture
        .write(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    let page = super::list(&mut person, &org, None, None, 2, 0x6210).await?;
    let listed: Vec<_> = page
        .sessions
        .iter()
        .map(|s| &s.central_session_id)
        .collect();
    if listed != [last, first] || page.next.is_some() {
        return Err(format!("unexpected person list {listed:?} or spurious continuation").into());
    }

    let statements = [damaged, incomplete].into_iter().map(|id| GuardedStatement {
        statement: Statement {
            sql: "UPDATE actor_machine_sessions SET agent_program='codex',settled_at=?,settled_cause=? WHERE central_session_id=?",
            args: vec![
                text(if id == damaged { "2026-01-02T00:00:01.000Z" } else { "2026-01-02T00:00:02.000Z" }),
                if id == damaged { text("invalid-ending") } else { SqlValue::Null },
                text(id.as_str()),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }).collect();
    fixture
        .write(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    let result = call_central::<EndedSessionsSinceRpc>(
        &mut link,
        org.clone(),
        EndedSessionsSince {
            since: "2026-01-01T00:00:00.000Z".to_owned().try_into()?,
            after: None,
            limit: 2_u8.try_into()?,
        },
        0x6211,
    )
    .await?;
    let TypedCallResult::Answered { reply } = result else {
        return Err("ended-since refused the mixed inventory".into());
    };
    let envelope = EndedSessionsSinceRpc::take_reply(reply).ok_or("expected ended-since reply")?;
    let listed: Vec<_> = envelope
        .body
        .sessions
        .iter()
        .map(|s| &s.central_session_id)
        .collect();
    if envelope.target != org || listed != [first, last] || envelope.body.next.is_some() {
        return Err(format!("unexpected ended list {listed:?}, target or continuation").into());
    }
    Ok([damaged.clone(), incomplete.clone()])
}

pub fn check_skip_reports(lines: &[String], ids: &[CentralSessionId; 2]) -> Result<()> {
    let reports: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("unreadable stored rows"))
        .collect();
    if reports.len() != 2 {
        return Err(format!(
            "expected two unreadable-session reports, got {}",
            reports.len()
        )
        .into());
    }
    for list in ["PersonSessions", "EndedSessionsSince"] {
        if !reports.iter().any(|line| {
            line.contains(&format!("list={list}"))
                && line.contains("count=2")
                && ids.iter().all(|id| line.contains(id.as_str()))
                && !line.contains("invalid-program")
                && !line.contains("invalid-ending")
        }) {
            return Err(format!("missing or unsafe {list} report").into());
        }
    }
    Ok(())
}

/// A reserved display name is legal in stored history. Missing half the identity is not.
pub async fn run_damaged_custom_session(
    fixture: &impl PortableSessionFixture,
) -> Result<CentralSessionId> {
    use fleet_identity_protocol::AgentProgram;

    let org = fixture.organization_id()?;
    let workspace = fixture.workspace_id()?;
    let machine = fixture.machine_a()?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let mut person = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let mut link = fixture.connect_machine(&machine.bearer, &[]).await?;
    let mut ids = Vec::new();
    let mut statements = Vec::new();
    for (index, name) in [(0, Some("Atlas")), (1, None), (2, Some("Claude"))] {
        let registered = register_ordinary(
            &mut link,
            &org,
            &workspace,
            &machine,
            &format!("custom-list-{index}"),
            0x6300 + index,
        )
        .await?;
        let id = registered.central_session_id;
        statements.push(GuardedStatement {
            statement: Statement {
                sql: "UPDATE actor_machine_sessions SET registered_at=?,agent_program='custom',
                    custom_agent_id='atlas',custom_agent_name=? WHERE central_session_id=?",
                args: vec![
                    text(&format!("2026-01-01T00:00:0{index}.000Z")),
                    name.map_or(SqlValue::Null, text),
                    text(id.as_str()),
                ],
            },
            expect: RowExpectation::Exactly(1),
        });
        ids.push(id);
    }
    fixture
        .write(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;

    let page = super::list(&mut person, &org, None, None, 2, 0x6310).await?;
    let [oldest, damaged, newest] = ids.as_slice() else {
        return Err("expected three registered sessions".into());
    };
    let listed: Vec<_> = page
        .sessions
        .iter()
        .map(|row| (&row.central_session_id, &row.agent_program))
        .collect();
    let expected = |name: &str| -> Result<AgentProgram> {
        Ok(AgentProgram::Custom {
            id: "atlas".parse()?,
            name: name.parse()?,
        })
    };
    if listed
        != [
            (newest, &expected("Claude")?),
            (oldest, &expected("Atlas")?),
        ]
        || page.next.is_some()
    {
        return Err(
            format!("unexpected custom session list {listed:?} or spurious continuation").into(),
        );
    }
    Ok(damaged.clone())
}

pub fn check_damaged_custom_session_report(
    lines: &[String],
    damaged: &CentralSessionId,
) -> Result<()> {
    let reports: Vec<_> = lines
        .iter()
        .filter(|line| line.contains("unreadable stored rows"))
        .collect();
    if !matches!(
        reports.as_slice(),
        [line] if line.contains("list=PersonSessions")
            && line.contains("count=1 ")
            && line.contains(damaged.as_str())
    ) {
        return Err("expected one PersonSessions report for the damaged custom session".into());
    }
    Ok(())
}
