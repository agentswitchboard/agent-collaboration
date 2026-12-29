//! V4: a person reaches a live approval only through an active membership whose role
//! grants `ApproveToolCalls` in the workspace the approval was raised in (`initiative/D123`).
//! Workspace Bot approvals are read only through `workspaceBot` by members of the bot's
//! workspace. Every scenario runs on both hosts through the real person socket.
use central_storage::SqlValue;
use serde_json::{Value, json};

use super::request::{decide, list, list_for_session, read};
use super::{
    AnswerClass, NOW_SECONDS, ORGANIZATION, OWNER, Person, PersonApprovalHarness, assert_count,
    assert_lost_reply, expect, expect_http_status, id, not_permitted, publish_person_floor,
    require, saved,
};
use crate::ConformanceResult;
use crate::signin_fixtures::approval_rows::{
    FixtureMembership, FixtureWorkspace, UNJOINED_FIXTURE_WORKSPACE, remove_membership,
    seed_bot_approval, seed_in_workspace, seed_membership,
};
use crate::signin_fixtures::approval_socket::SocketApprovalReply;
use crate::signin_fixtures::{MEMBER, MEMBER_SUBJECT};

const MEMBER_MEMBERSHIP: &str = "019f0000-0000-7000-8000-00000000c30a";
const WORKSPACE_BOT: &str = "workspaceBot";

pub enum MembershipCase {
    /// 105 joined rows interleaved with 40 unjoined rows page as 100 + 5, and a removal
    /// between the pages leaves the second page empty.
    InterleavedPages,
    /// An invited operator decides in their workspace without a second factor and
    /// never sees another workspace's request.
    MemberDecidesOnlyJoined,
    /// An Owner sees nothing in an unjoined workspace until `joinWorkspaceAsOwner`.
    OwnerJoinReveals,
    /// After removal a retained decision is no longer replayed: `notVisible`, no writes.
    DecideAfterRemoval,
    /// A retained-only retry needs today's membership: replayed before removal,
    /// refused by the link after it.
    ReplayAfterRemoval,
    /// A live machine-session approval without its provenance row fails as corrupt.
    MissingProvenance,
    /// Workspace Bot approvals are listed only to members of the bot's workspace.
    BotApprovalIsolation,
    /// A `sessionId` list shows only that session's requests, filtered before the page
    /// limit, and never a request outside the person's workspaces even when it matches.
    SessionScopedPages,
}

pub(super) async fn check_membership(
    host: &impl PersonApprovalHarness,
    owner: Person,
    case: MembershipCase,
) -> ConformanceResult<()> {
    match case {
        MembershipCase::InterleavedPages => interleaved_pages(host, &owner).await,
        MembershipCase::MemberDecidesOnlyJoined => member_decides_only_joined(host).await,
        MembershipCase::OwnerJoinReveals => owner_join_reveals(host).await,
        MembershipCase::DecideAfterRemoval => decide_after_removal(host, &owner).await,
        MembershipCase::ReplayAfterRemoval => replay_after_removal(host, owner).await,
        MembershipCase::MissingProvenance => missing_provenance(host, &owner).await,
        MembershipCase::BotApprovalIsolation => bot_approval_isolation(host, &owner).await,
        MembershipCase::SessionScopedPages => session_scoped_pages(host).await,
    }
}

fn unjoined(serial: u32) -> bool {
    serial.is_multiple_of(3) && serial <= 120
}

async fn interleaved_pages(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> ConformanceResult<()> {
    for serial in 1..=145 {
        let workspace = if unjoined(serial) {
            FixtureWorkspace::Unjoined
        } else {
            FixtureWorkspace::Approver
        };
        seed_in_workspace(host, serial, workspace).await?;
    }
    let joined: Vec<String> = (1..=145)
        .rev()
        .filter(|serial| !unjoined(*serial))
        .map(id)
        .collect();
    let (first_expected, rest_expected) = joined
        .split_at_checked(100)
        .ok_or("expected more than 100 joined rows")?;
    require(
        rest_expected.len() == 5,
        &json!({"expected":"105 joined rows"}),
    )?;
    let (first, cursor) = page(list("waiting", None).limit(100).send(host, owner).await?)?;
    require(
        first == first_expected && cursor.as_ref() == first_expected.last(),
        &json!({"expected":"the first 100 joined rows","items":first,"next":cursor}),
    )?;
    let cursor = cursor.ok_or("expected a cursor after the first page")?;
    let second = list("waiting", Some(&cursor)).limit(100);
    let (rest, after) = page(second.send(host, owner).await?)?;
    require(
        rest == rest_expected && after.is_none(),
        &json!({"expected":"the last 5 joined rows","items":rest,"next":after}),
    )?;

    remove_membership(host, FixtureWorkspace::Approver, OWNER).await?;
    let (removed, after) = page(second.send(host, owner).await?)?;
    require(
        removed.is_empty() && after.is_none(),
        &json!({"expected":"an empty page after removal","items":removed}),
    )?;
    expect(
        list("all", None).send(host, owner).await?,
        json!({"kind":"page","items":[],"next":null}),
    )?;
    assert_count(host, "SELECT COUNT(*) FROM actor_persons", 0).await?;
    assert_count(host, "SELECT COUNT(*) FROM runtime_request_log", 0).await
}

async fn member_decides_only_joined(host: &impl PersonApprovalHarness) -> ConformanceResult<()> {
    let joined = seed_in_workspace(host, 10, FixtureWorkspace::Approver).await?;
    let hidden = seed_in_workspace(host, 11, FixtureWorkspace::Unjoined).await?;
    seed_membership(
        host,
        MEMBER_MEMBERSHIP,
        FixtureWorkspace::Approver,
        MEMBER,
        FixtureMembership::InvitedOperator,
    )
    .await?;
    let mut member = Person::member(ORGANIZATION, NOW_SECONDS)?;
    member.permissions.push("approval:decide".to_owned());
    member.second_factor_at = None;
    expect_http_status(
        host.post_revision(&json!({"kind":"person","organizationId":ORGANIZATION,
            "personId":MEMBER,"subjectId":MEMBER_SUBJECT,"revision":member.revision,
            "state":"active"}))
            .await?,
        200,
    )?;

    let (items, _) = page(list("all", None).send(host, &member).await?)?;
    require(
        items == [joined.clone()],
        &json!({"expected":"only the joined request","items":items}),
    )?;
    let answer = AnswerClass::Once.answer();
    expect(
        read(&hidden).send(host, &member).await?,
        json!({"kind":"notVisible"}),
    )?;
    expect(
        decide(&hidden, &id(100), &answer)
            .send(host, &member)
            .await?,
        json!({"kind":"notVisible"}),
    )?;
    expect(
        decide(&joined, &id(101), &answer)
            .send(host, &member)
            .await?,
        json!({"kind":"savedDecision","decision":{
            "by":{"kind":"person","personId":MEMBER},"answer":answer}}),
    )?;
    assert_count(
        host,
        "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='waiting'",
        1,
    )
    .await
}

async fn owner_join_reveals(host: &impl PersonApprovalHarness) -> ConformanceResult<()> {
    let witness = Person::witnessing_owner(ORGANIZATION, NOW_SECONDS)?;
    let joined = seed_in_workspace(host, 10, FixtureWorkspace::Approver).await?;
    let first = seed_in_workspace(host, 11, FixtureWorkspace::Unjoined).await?;
    let second = seed_in_workspace(host, 12, FixtureWorkspace::Unjoined).await?;
    let (items, _) = page(list("all", None).send(host, &witness).await?)?;
    require(
        items == [joined.clone()],
        &json!({"expected":"no unjoined rows before the Owner joins","items":items}),
    )?;
    expect(
        read(&first).send(host, &witness).await?,
        json!({"kind":"notVisible"}),
    )?;

    let mut socket = host.person_socket().connect(&witness).await?;
    socket
        .join_as_owner(ORGANIZATION, UNJOINED_FIXTURE_WORKSPACE)
        .await?;
    let (items, _) = page(list("all", None).call(&mut socket).await?)?;
    require(
        items == [second, first.clone(), joined],
        &json!({"expected":"every row once the Owner joins","items":items}),
    )?;
    let answer = AnswerClass::Once.answer();
    expect(
        decide(&first, &id(100), &answer).call(&mut socket).await?,
        saved(&answer),
    )
}

async fn decide_after_removal(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> ConformanceResult<()> {
    let request = seed_in_workspace(host, 10, FixtureWorkspace::Approver).await?;
    let answer = AnswerClass::Once.answer();
    let call = decide(&request, &id(100), &answer);
    let first = call.send(host, owner).await?;
    expect(first.clone(), saved(&answer))?;
    require(
        call.send(host, owner).await? == first,
        &json!({"expected":"the retained decision replays before removal"}),
    )?;
    let before = stored_rows(host).await?;

    remove_membership(host, FixtureWorkspace::Approver, OWNER).await?;
    expect(call.send(host, owner).await?, json!({"kind":"notVisible"}))?;
    require(
        stored_rows(host).await? == before,
        &json!({"expected":"no approval or request-log write after removal"}),
    )
}

async fn replay_after_removal(
    host: &impl PersonApprovalHarness,
    mut owner: Person,
) -> ConformanceResult<()> {
    let request = seed_in_workspace(host, 10, FixtureWorkspace::Approver).await?;
    let answer = AnswerClass::Once.answer();
    let operation = id(100);
    let call = decide(&request, &operation, &answer);
    host.lose_reply_after_apply(&operation).await?;
    assert_lost_reply(call.send(host, &owner).await?)?;

    // Without approval:decide only the retained-only retry can answer.
    publish_person_floor(host, 5, "active").await?;
    owner.revision = 5;
    owner
        .permissions
        .retain(|permission| permission != "approval:decide");
    expect(call.send(host, &owner).await?, saved(&answer))?;
    let before = stored_rows(host).await?;

    remove_membership(host, FixtureWorkspace::Approver, OWNER).await?;
    assert_eq!(call.send(host, &owner).await?, not_permitted());
    require(
        stored_rows(host).await? == before,
        &json!({"expected":"no approval or request-log write after removal"}),
    )
}

async fn missing_provenance(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> ConformanceResult<()> {
    let request = seed_in_workspace(host, 10, FixtureWorkspace::Approver).await?;
    host.write(
        "DELETE FROM approval_requests WHERE approval_row_id=?1",
        vec![SqlValue::Text(id(1010))],
    )
    .await?;
    let before = stored_rows(host).await?;
    let (items, next) = page(list("all", None).send(host, owner).await?)?;
    require(
        items.is_empty() && next.is_none(),
        &json!({"expected":"no visible item from missing provenance"}),
    )?;
    assert_lost_reply(read(&request).send(host, owner).await?)?;
    assert_lost_reply(
        decide(&request, &id(100), &AnswerClass::Once.answer())
            .send(host, owner)
            .await?,
    )?;
    require(
        stored_rows(host).await? == before,
        &json!({"expected":"a corrupt request is never settled or retained"}),
    )
}

async fn bot_approval_isolation(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> ConformanceResult<()> {
    let joined = seed_bot_approval(host, 10, FixtureWorkspace::Approver).await?;
    let hidden = seed_bot_approval(host, 11, FixtureWorkspace::Unjoined).await?;
    let mut socket = host.person_socket().connect(owner).await?;
    require(
        bot_approvals(&mut socket).await? == [joined.clone()],
        &json!({"expected":"only the joined workspace's bot approval"}),
    )?;
    // The Person approval surface never carries Workspace Bot approvals.
    expect(
        read(&joined).call(&mut socket).await?,
        json!({"kind":"notVisible"}),
    )?;

    let witness = Person::witnessing_owner(ORGANIZATION, NOW_SECONDS)?;
    let mut socket = host.person_socket().connect(&witness).await?;
    socket
        .join_as_owner(ORGANIZATION, UNJOINED_FIXTURE_WORKSPACE)
        .await?;
    require(
        bot_approvals(&mut socket).await? == [joined, hidden],
        &json!({"expected":"both bot approvals once the Owner joins"}),
    )
}

async fn bot_approvals(
    socket: &mut crate::signin_fixtures::approval_socket::PersonApprovalSocket,
) -> ConformanceResult<Vec<String>> {
    let reply = socket
        .call(
            WORKSPACE_BOT,
            ORGANIZATION,
            &json!({"kind":"listBotApprovals"}),
        )
        .await?;
    let body: Value = serde_json::from_slice(&reply.answer()?)?;
    let approvals = body
        .pointer("/answer/approvals")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("expected listed bot approvals, got {body}"))?;
    approvals
        .iter()
        .map(|approval| {
            approval
                .get("approvalRequestId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("expected an approval id in {approval}").into())
        })
        .collect()
}

async fn session_scoped_pages(host: &impl PersonApprovalHarness) -> ConformanceResult<()> {
    let (joined_session, unjoined_session) = (
        FixtureWorkspace::Approver.holder(),
        FixtureWorkspace::Unjoined.holder(),
    );
    for serial in 1..=145 {
        let workspace = if unjoined(serial) {
            FixtureWorkspace::Unjoined
        } else {
            FixtureWorkspace::Approver
        };
        seed_in_workspace(host, serial, workspace).await?;
    }
    let newest_first = |hidden: bool| -> Vec<String> {
        (1..=145)
            .rev()
            .filter(|serial| unjoined(*serial) == hidden)
            .map(id)
            .collect()
    };
    let (joined, hidden) = (newest_first(false), newest_first(true));
    let empty = json!({"kind":"page","items":[],"next":null});
    let witness = Person::witnessing_owner(ORGANIZATION, NOW_SECONDS)?;
    let mut socket = host.person_socket().connect(&witness).await?;

    // Naming a session never reaches past the person's workspaces (D123), and a session
    // that raised nothing lists an empty page rather than an error.
    for session in [unjoined_session.to_owned(), id(9999)] {
        expect(
            list_for_session("all", None, Some(&session))
                .call(&mut socket)
                .await?,
            empty.clone(),
        )?;
    }

    // Once the Owner joins, both sessions' requests are visible; each session lists only
    // its own, so the joined session's 105 requests still page as 100 + 5.
    socket
        .join_as_owner(ORGANIZATION, UNJOINED_FIXTURE_WORKSPACE)
        .await?;
    let (pages, sessions) = every_page(&mut socket, "waiting", Some(joined_session)).await?;
    let (first_expected, rest_expected) = joined
        .split_at_checked(100)
        .ok_or("expected more than 100 joined rows")?;
    require(
        pages == [first_expected, rest_expected]
            && sessions.iter().all(|session| session == joined_session),
        &json!({"expected":"the joined session's 105 requests as 100 + 5","pages":pages}),
    )?;
    let (pages, sessions) = every_page(&mut socket, "all", Some(unjoined_session)).await?;
    require(
        pages == [hidden.clone()] && sessions.iter().all(|session| session == unjoined_session),
        &json!({"expected":"only the unjoined session's 40 requests","pages":pages}),
    )?;

    // Without a session every request is listed, each naming the session that raised it.
    let (pages, sessions) = every_page(&mut socket, "waiting", None).await?;
    let listed: Vec<&String> = pages.iter().flatten().collect();
    let expected: Vec<String> = (1..=145).rev().map(id).collect();
    let named_correctly = listed.iter().zip(&sessions).all(|(request, session)| {
        let raised_by = if hidden.contains(request) {
            unjoined_session
        } else {
            joined_session
        };
        session == raised_by
    });
    require(
        listed == expected.iter().collect::<Vec<_>>()
            && sessions.len() == expected.len()
            && named_correctly,
        &json!({"expected":"all 145 requests, each naming its session","pages":pages,
            "sessions":sessions}),
    )?;

    // Ending one request on `joined_session` distinguishes `waiting` from `all` for the same
    // session (100 + 4 waiting vs 100 + 5 all), each item still carrying `joined_session`.
    let (ended, still_waiting) = joined.split_first().ok_or("expected a joined request")?;
    let answer = AnswerClass::Once.answer();
    expect(
        decide(ended, &id(500), &answer).call(&mut socket).await?,
        saved(&answer),
    )?;
    let (waiting_pages, waiting_sessions) =
        every_page(&mut socket, "waiting", Some(joined_session)).await?;
    let (waiting_first, waiting_rest) = still_waiting
        .split_at_checked(100)
        .ok_or("expected more than 100 remaining waiting rows")?;
    require(
        waiting_pages == [waiting_first, waiting_rest]
            && waiting_sessions.len() == still_waiting.len()
            && waiting_sessions
                .iter()
                .all(|session| session == joined_session),
        &json!({"expected":"only the joined session's 104 waiting requests",
            "pages":waiting_pages,"sessions":waiting_sessions}),
    )?;
    let (all_pages, all_sessions) = every_page(&mut socket, "all", Some(joined_session)).await?;
    require(
        all_pages == [first_expected, rest_expected]
            && all_sessions.len() == joined.len()
            && all_sessions.iter().all(|session| session == joined_session),
        &json!({"expected":"all 105 joined session requests including the ended one",
            "pages":all_pages,"sessions":all_sessions}),
    )
}

/// Every page of one listing on `socket`, and the session each listed request names.
async fn every_page(
    socket: &mut crate::signin_fixtures::approval_socket::PersonApprovalSocket,
    filter: &str,
    session: Option<&str>,
) -> ConformanceResult<(Vec<Vec<String>>, Vec<String>)> {
    let (mut pages, mut sessions, mut cursor) = (Vec::new(), Vec::new(), None::<String>);
    loop {
        let reply = list_for_session(filter, cursor.as_deref(), session)
            .limit(100)
            .call(socket)
            .await?;
        let body: Value = serde_json::from_slice(&reply.answer()?)?;
        let items = body
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("expected an approval page, got {body}"))?;
        let mut ids = Vec::with_capacity(items.len());
        for item in items {
            let field = |name: &str| {
                item.get(name)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| format!("expected {name} in {item}"))
            };
            ids.push(field("requestId")?);
            sessions.push(field("sessionId")?);
        }
        pages.push(ids);
        match body.get("next").and_then(Value::as_str).map(str::to_owned) {
            Some(next) if pages.len() <= 3 => cursor = Some(next),
            Some(next) => return Err(format!("unexpected fourth page cursor {next}").into()),
            None => return Ok((pages, sessions)),
        }
    }
}

/// The request ids and cursor of one person approval page.
fn page(reply: SocketApprovalReply) -> ConformanceResult<(Vec<String>, Option<String>)> {
    let body: Value = serde_json::from_slice(&reply.answer()?)?;
    let items = body
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("expected an approval page, got {body}"))?;
    let ids = items
        .iter()
        .map(|item| {
            item.get("requestId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("expected a request id in {item}").into())
        })
        .collect::<ConformanceResult<Vec<_>>>()?;
    let next = body.get("next").and_then(Value::as_str).map(str::to_owned);
    Ok((ids, next))
}

/// Every approval, decision and request-log row, to show a refused call wrote nothing.
async fn stored_rows(host: &impl PersonApprovalHarness) -> ConformanceResult<Vec<Vec<SqlValue>>> {
    let mut rows = host
        .read("SELECT * FROM approval_lifecycle_requests ORDER BY approval_row_id")
        .await?;
    rows.extend(
        host.read("SELECT * FROM approval_requests ORDER BY approval_row_id")
            .await?,
    );
    rows.extend(
        host.read("SELECT * FROM runtime_request_log ORDER BY 1")
            .await?,
    );
    rows.extend(host.read("SELECT * FROM approval_applying_time").await?);
    Ok(rows)
}
