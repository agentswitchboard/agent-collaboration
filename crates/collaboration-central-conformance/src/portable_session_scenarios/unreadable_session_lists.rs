//! One damaged and one incomplete row per projection, through both real links.
use super::super::{
    PortableSessionFixture, call_central, install_owner_and_member_floors, owner_with_fresh_2fa,
    register_ordinary, text,
};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    ListPersonSessions, PersonSessionCursor, PersonSessionState,
};
use central_link_protocol::{
    CentralLinkRpc, TypedCallResult, session_lifecycle_rpc::EndedSessionsSinceRpc,
};
use central_storage::{
    AlarmUpdate, GuardedStatement, RowExpectation, SqlValue, Statement, StatementBatch,
};
use fleet_identity_protocol::{
    AttachmentGeneration, EndedSessionsSince, HarnessKind, SessionTime, SessionTitle,
};
use serde::{Deserialize, Serialize};
use workspace_ids::{CentralSessionId, SessionRef, WorkspaceId};

// Strict v0.1.281 contracts. Read the original payload so an explicitly
// serialized null cannot disappear in a round trip through current types.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacyPage {
    sessions: Vec<LegacySession>,
    #[serde(deserialize_with = "Option::deserialize")]
    next: Option<PersonSessionCursor>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegacySession {
    central_session_id: CentralSessionId,
    read_address: SessionRef,
    attachment_generation: AttachmentGeneration,
    workspace_id: WorkspaceId,
    agent_program: HarnessKind,
    #[serde(deserialize_with = "Option::deserialize")]
    title: Option<SessionTitle>,
    session_state: PersonSessionState,
    registered_at: SessionTime,
    #[serde(deserialize_with = "Option::deserialize")]
    settled_at: Option<SessionTime>,
}

fn check_legacy_page(wire: &str) -> Result<()> {
    let frame: serde_json::Value = serde_json::from_str(wire)?;
    let body = frame
        .pointer("/result/reply/envelope/body")
        .ok_or("missing session page")?;
    let decoded: LegacyPage = serde_json::from_value(body.clone())?;
    if &serde_json::to_value(decoded)? != body {
        return Err("legacy person session page changed during strict round trip".into());
    }
    Ok(())
}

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
    let mut statements: Vec<_> = ids.iter().enumerate().map(|(index, id)| GuardedStatement {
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
    statements.push(GuardedStatement {
        statement: Statement {
            sql: "UPDATE actor_machine_sessions SET session_state='closed',closed_at='2026-01-01T01:00:00.000Z',settled_at=NULL,settled_cause=NULL,working_folder='/project',summary='Release notes' WHERE central_session_id=?",
            args: vec![text(last.as_str())],
        },
        expect: RowExpectation::Exactly(1),
    });
    fixture
        .write(StatementBatch {
            statements,
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    let legacy_request: ListPersonSessions =
        serde_json::from_value(serde_json::json!({"limit": 2}))?;
    let (legacy, wire) = super::list_page(&mut person, &org, legacy_request, 0x620f).await?;
    check_legacy_page(&wire)?;
    let page = super::list(&mut person, &org, None, None, 2, 0x6210).await?;
    assert_eq!(page.unreadable_records, Some(2));
    let closed = page
        .sessions
        .first()
        .ok_or("no closed session on extended page")?;
    assert_eq!(
        closed.working_folder.as_ref().map(|value| value.as_str()),
        Some("/project")
    );
    assert_eq!(
        closed.summary.as_ref().map(|value| value.as_str()),
        Some("Release notes")
    );
    assert_eq!(
        closed.closed_at.as_ref().map(SessionTime::as_str),
        Some("2026-01-01T01:00:00.000Z")
    );
    assert!(serde_json::from_value::<LegacyPage>(serde_json::to_value(&page)?).is_err());
    assert_eq!(legacy.unreadable_records, None);
    assert_eq!(legacy.next, page.next);
    assert_eq!(
        legacy
            .sessions
            .iter()
            .map(|s| &s.central_session_id)
            .collect::<Vec<_>>(),
        [last, first]
    );
    let listed: Vec<_> = page
        .sessions
        .iter()
        .map(|s| &s.central_session_id)
        .collect();
    if listed != [last, first] || page.next.is_some() {
        return Err(format!("unexpected person list {listed:?} or spurious continuation").into());
    }

    let mut statements: Vec<_> = [damaged, incomplete].into_iter().map(|id| GuardedStatement {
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
    statements.push(GuardedStatement {
        statement: Statement {
            sql: "UPDATE actor_machine_sessions SET session_state='ended',closed_at=NULL,settled_at='2026-01-02T00:00:03.000Z',settled_cause='ended_for_good' WHERE central_session_id=?",
            args: vec![text(last.as_str())],
        },
        expect: RowExpectation::Exactly(1),
    });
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
    if reports.len() != 3 {
        return Err(format!(
            "expected two person and one machine unreadable-session reports, got {}",
            reports.len()
        )
        .into());
    }
    for (list, expected) in [("PersonSessions", 2), ("EndedSessionsSince", 1)] {
        if reports
            .iter()
            .filter(|line| {
                line.contains(&format!("list={list}"))
                    && line.contains("count=2")
                    && ids.iter().all(|id| line.contains(id.as_str()))
                    && !line.contains("invalid-program")
                    && !line.contains("invalid-ending")
            })
            .count()
            != expected
        {
            return Err(format!("missing or unsafe {list} report").into());
        }
    }
    Ok(())
}
