//! Approval notices on the production transport and the owning deadline runner.
use super::{
    AnswerClass, InitialApproval, Person, PersonApprovalHarness, assert_count, decide, expect, id,
    list, saved, seed, text,
};
use crate::{
    ConformanceResult as Result,
    signin_fixtures::{
        approval_socket::PersonApprovalSocket,
        person_link::{self, live_sync::subscribe},
    },
};
use reqwest_websocket::Message;
use serde_json::{Value, json};

async fn observer(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> Result<PersonApprovalSocket> {
    let mut client = host
        .person_socket()
        .connect_with_lifetime(owner, 3600)
        .await?;
    subscribe(&mut client.socket, &["approvals"], &["approvals"]).await?;
    Ok(client)
}

async fn exactly_one(client: &mut PersonApprovalSocket) -> Result<()> {
    let Message::Text(text) = person_link::read(&mut client.socket, "approval notice").await?
    else {
        return Err("closed before approvals notice".into());
    };
    assert_eq!(
        serde_json::from_str::<Value>(&text)?,
        json!({"kind":"centralChanged","topics":["approvals"]})
    );
    subscribe(&mut client.socket, &[], &[]).await
}

async fn deadline(host: &impl PersonApprovalHarness, serial: u32) -> Result<()> {
    seed(
        host,
        serial,
        AnswerClass::Once,
        InitialApproval::PastDeadline,
    )
    .await?;
    host.write("INSERT INTO engine_due_entries(due_entry_id,work_kind,entry_role,subject_key,occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
        SELECT ?1,'approval_request','item',approval_row_id,deadline_ms,deadline_ms,deadline_ms,created_at,updated_at
        FROM approval_lifecycle_requests WHERE request_id=?2", vec![text(id(3000+serial)), text(id(serial))]).await
}

pub(super) async fn alarm(host: &impl PersonApprovalHarness, owner: &Person) -> Result<()> {
    let mut observers = Vec::new();
    for _ in 0..30 {
        observers.push(observer(host, owner).await?);
    }
    for serial in 1..=200 {
        deadline(host, serial).await?;
    }
    host.drive_approval_alarm().await?;
    assert_count(
        host,
        "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='ended'",
        200,
    )
    .await?;
    for client in &mut observers {
        exactly_one(client).await?;
    }
    Ok(())
}

pub(super) async fn after_reply(host: &impl PersonApprovalHarness, owner: &Person) -> Result<()> {
    let mut client = observer(host, owner).await?;
    deadline(host, 11).await?;
    // A workspace create commits and schedules the due drain, but cannot itself mark approvals.
    let operation = super::super::fresh_request_id(super::NOW_SECONDS)?;
    person_link::create_workspace_on_person_link(
        &mut client.socket,
        super::ORGANIZATION,
        &operation,
        "After reply",
        1,
    )
    .await?;
    exactly_one(&mut client).await?;
    assert_count(
        host,
        "SELECT COUNT(*) FROM approval_lifecycle_requests WHERE record_state='ended'",
        1,
    )
    .await
}

pub(super) async fn read_and_decide(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> Result<()> {
    let mut client = observer(host, owner).await?;
    let request = seed(host, 10, AnswerClass::Once, InitialApproval::Waiting).await?;
    seed(host, 20, AnswerClass::Once, InitialApproval::PastDeadline).await?;
    let page = list("waiting", None).call(&mut client).await?.answer()?;
    assert_eq!(
        serde_json::from_slice::<Value>(&page)?.pointer("/items/0/requestId"),
        Some(&json!(request))
    );
    subscribe(&mut client.socket, &["approvals"], &["approvals"]).await?;
    let answer = AnswerClass::Once.answer();
    expect(
        decide(&request, &id(100), &answer)
            .send(host, owner)
            .await?,
        saved(&answer),
    )?;
    exactly_one(&mut client).await
}
