use super::{
    AlarmUpdate, BoundSession, CentralSessionId, GuardedStatement, PAGED_PER_GROUP,
    PortableSessionFixture, Result, RowExpectation, SqlValue, Statement, StatementBatch, text,
};
/// Mixes the paged sessions' registration times so the walk order is neither
/// registration order nor id order: every odd row of a group takes the time
/// of the mirrored group (first with last), which ties it with rows minted at
/// another second. Returns the order V21 names for every listed session,
/// `alpha` included: newest `registered_at` first, ties by id, highest first.
pub(super) async fn mix_registration_times(
    fixture: &impl PortableSessionFixture,
    paged: &[BoundSession],
    alpha: &BoundSession,
) -> Result<Vec<CentralSessionId>> {
    let per_group = usize::try_from(PAGED_PER_GROUP)?;
    let mut group_times = Vec::new();
    for group in paged.chunks(per_group) {
        let first = group.first().ok_or("an empty registration group")?;
        group_times.push(registered_at(fixture, &first.central_session_id).await?);
    }
    if !group_times
        .windows(2)
        .all(|pair| matches!(pair, [earlier, later] if earlier < later))
    {
        return Err(format!("registration groups share a time: {group_times:?}").into());
    }
    let mut moves = Vec::new();
    let mut listed = Vec::new();
    for (group, (sessions, own_time)) in paged.chunks(per_group).zip(&group_times).enumerate() {
        let mirrored = group_times
            .iter()
            .rev()
            .nth(group)
            .ok_or("no mirrored registration group")?;
        for (index, session) in sessions.iter().enumerate() {
            let time = if index % 2 == 1 { mirrored } else { own_time };
            moves.push(GuardedStatement {
                statement: Statement {
                    sql: "UPDATE actor_machine_sessions SET registered_at = ?1 \
                          WHERE central_session_id = ?2",
                    args: vec![text(time), text(session.central_session_id.as_str())],
                },
                expect: RowExpectation::Exactly(1),
            });
            listed.push((time.clone(), session.central_session_id.clone()));
        }
    }
    fixture
        .write(StatementBatch {
            statements: moves,
            alarm: AlarmUpdate::Unchanged,
        })
        .await?;
    listed.push((
        registered_at(fixture, &alpha.central_session_id).await?,
        alpha.central_session_id.clone(),
    ));
    listed.sort_by(|left, right| right.cmp(left));
    let expected: Vec<CentralSessionId> = listed.into_iter().map(|(_, id)| id).collect();
    // The mix must separate the stored order from id order and from
    // registration order, or an ORDER BY on either alone would pass.
    let mut by_id = expected.clone();
    by_id.sort_by(|left, right| right.cmp(left));
    let newest_registered_first: Vec<_> = paged
        .iter()
        .rev()
        .map(|s| s.central_session_id.clone())
        .chain([alpha.central_session_id.clone()])
        .collect();
    if expected == by_id || expected == newest_registered_first {
        return Err(
            "mixed registration times left the walk order equal to id or registration order".into(),
        );
    }
    Ok(expected)
}

async fn registered_at(
    fixture: &impl PortableSessionFixture,
    session: &CentralSessionId,
) -> Result<String> {
    let rows = fixture
        .read(Statement {
            sql: "SELECT registered_at FROM actor_machine_sessions WHERE central_session_id = ?1",
            args: vec![text(session.as_str())],
        })
        .await?
        .rows;
    match rows.as_slice() {
        [row] => match row.as_slice() {
            [SqlValue::Text(at)] => Ok(at.clone()),
            other => Err(format!("unexpected registered_at row {other:?}").into()),
        },
        other => Err(format!("expected one registered_at row, got {other:?}").into()),
    }
}
