//! Exercise the same statements and bind positions on both concrete SQLite backends.
use super::super::{
    MACHINE_B, PortableSessionFixture, Result, owner_with_fresh_2fa, reattach_and_bind_capturing,
    register_ordinary, text, utc, uuid_key,
};
use super::{recipient, seed_notices, write_rows};
use central_storage::{SqlValue, Statement};
use workspace_ids::SessionRef;
use workspace_model::central_mail::SessionQueue;

pub trait QueueFixture: PortableSessionFixture {
    fn queue(&self, session: &SessionRef) -> impl Future<Output = Result<SessionQueue>>;
}

macro_rules! page_sql {
    () => {
        include_str!("../../../fleet-mail/src/queries/read_windowed_page.sql")
    };
}
const PAGE: &str = page_sql!();
const PAGE_PLAN: &str = concat!("EXPLAIN QUERY PLAN ", page_sql!());
const SESSION_PLAN: &str = concat!(
    "EXPLAIN QUERY PLAN ",
    include_str!("../../../fleet-mail/src/queries/read_session_queue.sql")
);
const ALL_MACHINES: &str = concat!(
    "EXPLAIN QUERY PLAN ",
    include_str!("../../../fleet-machine-login/src/queries/read_organization_machine_page.sql")
);
const JOINED_MACHINES: &str = concat!(
    "EXPLAIN QUERY PLAN ",
    include_str!(
        "../../../fleet-machine-login/src/queries/read_joined_organization_machine_page.sql"
    )
);

async fn details(
    fixture: &impl PortableSessionFixture,
    sql: &'static str,
    args: Vec<SqlValue>,
) -> Result<Vec<String>> {
    let plan = fixture.read(Statement { sql, args }).await?;
    let column = plan
        .columns
        .iter()
        .position(|name| name == "detail")
        .ok_or("no plan detail")?;
    let mut details = vec![];
    for row in plan.rows {
        let Some(SqlValue::Text(detail)) = row.get(column) else {
            return Err("missing plan detail".into());
        };
        details.push(detail.replace(' ', ""));
    }
    eprintln!("mail EQP {details:?}");
    Ok(details)
}

fn assert_seeks(plan: &[String], portable: bool) {
    for table in ["m", "mail_messages", "ts", "s", "actor_machine_sessions"] {
        assert!(
            !plan.iter().any(|line| line == &format!("SCAN{table}")
                || line.starts_with(&format!("SCAN{table}USING"))),
            "{plan:?}"
        );
    }
    for field in ["target_machine_id", "target_central_session_id"] {
        assert!(
            plan.iter().any(|line| line.starts_with("SEARCHm")
                && line.contains(&format!("({field}=?"))
                && (!portable
                    || line.contains("AND(created_at,message_id)>(?,?)")
                    || line.contains("ANDcreated_at>?"))),
            "{field}: {plan:?}"
        );
    }
}

pub async fn query_plans(fixture: &impl PortableSessionFixture) -> Result<()> {
    let machine = fixture.machine_a()?.machine_id;
    for filter in [SqlValue::Null, text(&uuid_key(7))] {
        for cursor in [None, Some("2026-12-01T00:00:00.000Z")] {
            let plan = details(
                fixture,
                PAGE_PLAN,
                vec![
                    text(machine.as_str()),
                    text("2026-12-02T00:00:00.000Z"),
                    cursor.map_or(SqlValue::Null, text),
                    cursor.map_or(SqlValue::Null, |_| text(&uuid_key(9))),
                    SqlValue::Integer(5_i64.try_into()?),
                    filter.clone(),
                ],
            )
            .await?;
            assert_seeks(&plan, true);
            let fixed = plan
                .iter()
                .position(|line| line.contains("(target_machine_id=?"))
                .ok_or("missing fixed seek")?;
            assert!(
                !plan
                    .iter()
                    .skip(fixed)
                    .take_while(|line| !line.starts_with("SCAN"))
                    .any(|line| line.contains("USETEMPB-TREE")),
                "{plan:?}"
            );
        }
    }
    let queue = details(
        fixture,
        SESSION_PLAN,
        vec![text(machine.as_str()), text("agent")],
    )
    .await?;
    assert_seeks(&queue, false);
    assert!(
        queue.iter().any(|line| line.starts_with("SEARCHs")
            && line.contains("(current_machine_id=?ANDcurrent_agent_session_id=?)")),
        "{queue:?}"
    );
    for sql in [ALL_MACHINES, JOINED_MACHINES] {
        let mut args = vec![text("all"), text(""), SqlValue::Integer(10_i64.try_into()?)];
        if sql == JOINED_MACHINES {
            args.push(text("[]"));
        }
        let plan = details(fixture, sql, args).await?;
        assert!(plan.iter().any(|line| line.starts_with("SEARCHendedUSING") && line.contains("(machine_id=?)")), "{plan:?}");
        assert!(
            !plan
                .iter()
                .any(|line| line.contains("USETEMPB-TREE") || line.starts_with("SCANended")),
            "{plan:?}"
        );
    }
    Ok(())
}

pub async fn reattached_queue(fixture: &impl QueueFixture) -> Result<()> {
    let original = recipient(fixture).await?;
    seed_notices(fixture, &original, 1, 1, true).await?;
    let machine = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf604), true)
        .await?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    let org = fixture.organization_id()?;
    let mut owner = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let (moved, _) = reattach_and_bind_capturing(
        fixture,
        &mut owner,
        &mut socket,
        &original,
        &machine,
        "moved",
        0xf6100,
    )
    .await?;
    seed_notices(fixture, &moved, 2, 2, true).await?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET target_central_session_id=NULL WHERE message_id=?1",
        vec![text(&uuid_key(2))],
        1,
    )
    .await?;
    write_rows(
        fixture,
        "UPDATE mail_messages SET target_central_session_id=?1 WHERE message_id=?2",
        vec![text(&uuid_key(0xdead)), text(&uuid_key(3))],
        1,
    )
    .await?;
    let queue = fixture.queue(&moved.address).await?;
    assert_eq!(
        queue
            .messages
            .iter()
            .map(|m| m.message_id.to_string())
            .collect::<Vec<_>>(),
        [uuid_key(1), uuid_key(2)]
    );
    assert!(queue.messages.iter().all(|m| m.target == moved.address));
    assert!(fixture.queue(&original.address).await?.messages.is_empty());
    Ok(())
}

pub async fn page_walk(
    fixture: &impl PortableSessionFixture,
    skew: &[u32],
    limit: usize,
) -> Result<()> {
    let first = recipient(fixture).await?;
    let machine = fixture.machine_a()?;
    let mut socket = fixture.connect_machine(&machine.bearer, &[]).await?;
    let other = register_ordinary(
        &mut socket,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &machine,
        "another",
        0xc060,
    )
    .await?;
    let remote = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf604), true)
        .await?;
    let mut remote_socket = fixture.connect_machine(&remote.bearer, &[]).await?;
    let third = register_ordinary(
        &mut remote_socket,
        &fixture.organization_id()?,
        &fixture.workspace_id()?,
        &remote,
        "other-machine",
        0xc070,
    )
    .await?;
    let timestamp = |offset: i64| -> Result<String> {
        Ok(utc(fixture.now_seconds() + offset)?
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    };
    let mut expected = vec![];
    for (index, offset) in skew.iter().enumerate() {
        let n = u32::try_from(index)? + 1;
        let target = match index % 6 {
            1 | 4 => &other,
            5 => &third,
            _ => &first,
        };
        let fixed = index % 3 == 0;
        seed_notices(fixture, target, n, 1, true).await?;
        let time = timestamp(-i64::from(*offset))?;
        let session = (!fixed).then(|| target.central_session_id.to_string());
        write_rows(fixture,"UPDATE mail_messages SET created_at=?1,target_central_session_id=?2 WHERE message_id=?3",
            vec![text(&time),session.as_deref().map_or(SqlValue::Null,text),text(&uuid_key(n))],1).await?;
        if target.address.machine_id == machine.machine_id {
            expected.push((
                time,
                uuid_key(n),
                session,
                target.address.session_id.to_string(),
            ));
        }
    }
    expected.sort();
    for filter in [
        None,
        Some(first.central_session_id.to_string()),
        Some(other.central_session_id.to_string()),
    ] {
        let rows: Vec<_> = expected
            .iter()
            .filter(|row| filter.is_none() || row.2 == filter)
            .collect();
        let mut cursor = None;
        for chunk in rows.chunks(limit).chain(std::iter::once(&[][..])) {
            let (time, id) = cursor.clone().unwrap_or((SqlValue::Null, SqlValue::Null));
            let page = fixture
                .read(Statement {
                    sql: PAGE,
                    args: vec![
                        text(machine.machine_id.as_str()),
                        text(&timestamp(0)?),
                        time,
                        id,
                        SqlValue::Integer(i64::try_from(limit)?.try_into()?),
                        filter.as_deref().map_or(SqlValue::Null, text),
                    ],
                })
                .await?;
            assert_eq!(page.rows.len(), chunk.len());
            for (actual, model) in page.rows.iter().zip(chunk) {
                assert_eq!(actual.first(), Some(&text(&model.1)));
                assert_eq!(actual.get(12), Some(&text(&model.0)));
                assert_eq!(
                    actual.get(17),
                    Some(&model.2.as_deref().map_or(SqlValue::Null, text))
                );
                let resolved = model.2.is_some();
                assert_eq!(
                    actual.get(18),
                    Some(&if resolved {
                        text(machine.machine_id.as_str())
                    } else {
                        SqlValue::Null
                    })
                );
                assert_eq!(
                    actual.get(19),
                    Some(&if resolved {
                        text(&model.3)
                    } else {
                        SqlValue::Null
                    })
                );
                assert_eq!(
                    actual.get(20),
                    Some(&if resolved {
                        SqlValue::Integer(1_i64.try_into()?)
                    } else {
                        SqlValue::Null
                    })
                );
                cursor = Some((text(&model.0), text(&model.1)));
            }
        }
    }
    Ok(())
}
