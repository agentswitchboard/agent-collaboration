//! Single-term witnesses for the notice read and the due occurrence read (guard map G52, G57).
//!
//! Each test seeds what the query must read beside one row that differs from it only in what
//! one WHERE term checks, then runs the shipped query file alone.
use super::guard_witness_sql_seed::{
    Bind::{self, Integer, Null, Text},
    ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT, OTHER_MACHINE, OTHER_ORGANIZATION,
    OTHER_SESSION, SESSION, SeededApprovalDatabase, SeededDestination, SeededDueEntry,
    SeededRequest, destination_id, row_id,
};

const NOTICES: &str = include_str!("../../src/queries/read_approval_notices.sql");
const DUE_OCCURRENCE: &str = include_str!("../../src/queries/read_approval_due_occurrence.sql");
const OCCURRENCE_MS: i64 = 1_795_000_300_000;

/// The admission term under test is now the current session address. Keep
/// both enrollments live, even when one field of the second address differs.
async fn seed_notice_sessions(database: &SeededApprovalDatabase, other: &SeededDestination) {
    for (machine, enrollment) in [(MACHINE, ENROLLMENT), (OTHER_MACHINE, OTHER_ENROLLMENT)] {
        database.execute(
            "INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at)
             VALUES (?1,'fixture','enrolled',1,'1970-01-01','1970-01-01')",
            &[Text(machine)],
        ).await.unwrap();
        database.execute(
            "INSERT INTO login_machine_approvals(approval_id,request_id,machine_id,label,allowed_workspaces,
             state,approved_by_person_id,permission_checked,base_generation,code_expires_at,created_at,updated_at)
             VALUES (?1,?1,?2,'fixture','[]','enrolled',?2,'machine:enroll',0,'1970-01-01','1970-01-01','1970-01-01')",
            &[Text(enrollment),Text(machine)],
        ).await.unwrap();
    }
    for (session, machine, enrollment) in [
        (SESSION, MACHINE, ENROLLMENT),
        (
            OTHER_SESSION,
            other.machine.unwrap(),
            other.enrollment.unwrap(),
        ),
    ] {
        database
            .execute(
                "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at)
            VALUES (?1,'session','1970-01-01','1970-01-01')",
                &[Text(session)],
            )
            .await
            .unwrap();
        database.execute(
            "INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,
             launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,
             workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,
             session_state,registered_at,created_at,updated_at)
             VALUES (?1,?2,?3,?1,?2,?3,?1,?4,'codex','ordinary','operator','fixture','unconfirmed',
             'active','1970-01-01','1970-01-01','1970-01-01')",
            &[Text(session),Text(machine),Text(enrollment),Text(super::native_approval_store::FIXTURE_WORKSPACE)],
        ).await.unwrap();
    }
}

/// Seeds request 1 with its parent destination 1 as the notice the read must list, then
/// `request` and `destination`, and lists the fixed machine's notices after `cursor`.
async fn notices_beside(
    request: SeededRequest,
    destination: SeededDestination,
    cursor: Bind<'_>,
) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    seed_notice_sessions(&database, &destination).await;
    database.insert_request(SeededRequest::waiting(1)).await;
    database
        .insert_destination(SeededDestination::parent(1, 1))
        .await;
    database.insert_request(request).await;
    database
        .insert_destination(SeededDestination {
            session: Some(OTHER_SESSION),
            ..destination
        })
        .await;
    database
        .read_first_column(
            NOTICES,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Integer(25 * super::fixtures::HOUR),
                cursor,
                Integer(10),
            ],
        )
        .await
}

#[tokio::test]
async fn a_destination_without_a_current_session_cannot_route_to_the_stored_address() {
    let database = SeededApprovalDatabase::open().await;
    let destination = SeededDestination::parent(1, 1);
    seed_notice_sessions(&database, &destination).await;
    database.insert_request(SeededRequest::waiting(1)).await;
    database
        .insert_destination(SeededDestination {
            session: Some("019b5000-0000-7000-8000-00000000e003"),
            ..destination
        })
        .await;
    let found = database
        .read_first_column(
            NOTICES,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Integer(25 * super::fixtures::HOUR),
                Null,
                Integer(10),
            ],
        )
        .await;
    assert_eq!(found, Ok(vec![]));
}

/// Seeds `entry`, then reads whether row 1's item is due at `OCCURRENCE_MS`.
async fn due_occurrence(entry: SeededDueEntry) -> Result<Vec<String>, String> {
    let database = SeededApprovalDatabase::open().await;
    database.insert_due_entry(entry).await;
    let row_one = row_id(1);
    database
        .read_first_column(DUE_OCCURRENCE, &[Text(&row_one), Integer(OCCURRENCE_MS)])
        .await
}

/// Row 1's approval item, due at `OCCURRENCE_MS`.
fn approval_item() -> SeededDueEntry {
    SeededDueEntry {
        id: 1,
        work_kind: "approval_request",
        role: "item",
        subject: row_id(1),
        occurrence_ms: OCCURRENCE_MS,
    }
}

#[tokio::test]
async fn notices_skip_a_destination_filed_under_another_organization() {
    // Arrange
    let destination = SeededDestination {
        organization: OTHER_ORGANIZATION,
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a destination filed under another organization"
    );
}

#[tokio::test]
async fn notices_skip_a_request_filed_under_another_organization() {
    // Arrange
    let request = SeededRequest {
        organization: OTHER_ORGANIZATION,
        ..SeededRequest::waiting(2)
    };

    // Act
    let listed = notices_beside(request, SeededDestination::parent(2, 2), Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a request filed under another organization"
    );
}

#[tokio::test]
async fn notices_skip_a_people_destination_on_the_machine() {
    // Arrange
    let destination = SeededDestination {
        kind: "people",
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a People destination as a session notice"
    );
}

#[tokio::test]
async fn notices_skip_a_destination_on_another_machine() {
    // Arrange
    let destination = SeededDestination {
        machine: Some(OTHER_MACHINE),
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a destination on another machine"
    );
}

#[tokio::test]
async fn notices_skip_a_destination_under_another_enrollment() {
    // Arrange
    let destination = SeededDestination {
        enrollment: Some(OTHER_ENROLLMENT),
        ..SeededDestination::parent(2, 2)
    };

    // Act
    let listed = notices_beside(SeededRequest::waiting(2), destination, Null).await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed a destination under another enrollment"
    );
}

#[tokio::test]
async fn notices_skip_an_ended_request() {
    // Act
    let listed = notices_beside(
        SeededRequest::owed(2),
        SeededDestination::parent(2, 2),
        Null,
    )
    .await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(1)]),
        "the notice read listed the destination of a request no longer waiting"
    );
}

#[tokio::test]
async fn notices_resume_after_the_cursor() {
    // Arrange
    let cursor = destination_id(1);

    // Act
    let listed = notices_beside(
        SeededRequest::waiting(2),
        SeededDestination::parent(2, 2),
        Text(&cursor),
    )
    .await;

    // Assert
    assert_eq!(
        listed,
        Ok(vec![destination_id(2)]),
        "the notice read listed a destination at or before its cursor"
    );
}

#[tokio::test]
async fn due_occurrence_skips_another_work_kinds_entry() {
    // Arrange
    let entry = SeededDueEntry {
        work_kind: "machine_event",
        ..approval_item()
    };

    // Act
    let found = due_occurrence(entry).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the due occurrence read took another work kind's entry for the approval item"
    );
}

#[tokio::test]
async fn due_occurrence_skips_an_entry_in_another_role() {
    // Arrange
    let entry = SeededDueEntry {
        role: "subject_attempt",
        ..approval_item()
    };

    // Act
    let found = due_occurrence(entry).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the due occurrence read took an entry in another role for the approval item"
    );
}

#[tokio::test]
async fn due_occurrence_skips_the_item_at_another_occurrence() {
    // Arrange
    let entry = SeededDueEntry {
        occurrence_ms: OCCURRENCE_MS + 1,
        ..approval_item()
    };

    // Act
    let found = due_occurrence(entry).await;

    // Assert
    assert_eq!(
        found,
        Ok(vec![]),
        "the due occurrence read took the approval item at another occurrence"
    );
}
