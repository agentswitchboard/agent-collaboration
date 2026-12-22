//! Single-term witnesses for the session and People page reads (guard map G92, G96).
//!
//! Each test seeds request 1 and its destination as the row the page must list, beside
//! request 2 and a destination that differ from them only in what one WHERE term checks,
//! then runs the shipped query file alone. A page read either lists expired endings or
//! lists what is still visible; each mode's cutoff arm is witnessed in its own mode.
use super::guard_witness_sql_seed::{
    Bind::{Integer, Null, Text},
    CUTOFF, ENROLLMENT, MACHINE, ORGANIZATION, OTHER_ENROLLMENT, OTHER_MACHINE, OTHER_ORGANIZATION,
    OTHER_SESSION, SESSION, SeededApprovalDatabase, SeededDestination, SeededRequest, row_id,
};

const SESSION_PAGE: &str = include_str!("../../src/queries/read_session_approval_page.sql");
const REQUEST_PAGE: &str = include_str!("../../src/queries/read_person_approval_request_page.sql");
const PEOPLE_PAGE: &str = include_str!("../../src/queries/read_person_approval_page.sql");

/// Which rows a page lists: `Visible` rows not past the cutoff, or `Expired` endings past it.
#[derive(Clone, Copy)]
enum PageMode {
    Visible,
    Expired,
}

impl PageMode {
    fn flag(self) -> i64 {
        match self {
            Self::Visible => 0,
            Self::Expired => 1,
        }
    }
}

/// The two requests and destinations a page witness seeds, listed row first.
struct PageRows {
    listed: (SeededRequest, SeededDestination),
    excluded: (SeededRequest, SeededDestination),
}

async fn seeded(rows: PageRows) -> SeededApprovalDatabase {
    let database = SeededApprovalDatabase::open().await;
    for (request, destination) in [rows.listed, rows.excluded] {
        database.insert_request(request).await;
        database.insert_destination(destination).await;
    }
    database
}

/// Reads `SESSION`'s page in the fixed scope from the start, in `mode`, at `CUTOFF`.
async fn session_page(rows: PageRows, mode: PageMode) -> Result<Vec<String>, String> {
    seeded(rows)
        .await
        .read_first_column(
            SESSION_PAGE,
            &[
                Text(ORGANIZATION),
                Text(MACHINE),
                Text(ENROLLMENT),
                Text(SESSION),
                Null,
                Text(CUTOFF),
                Integer(mode.flag()),
                Integer(10),
            ],
        )
        .await
}

/// Reads the fixed organization's People request page from the start, endings included.
async fn request_page(rows: PageRows, mode: PageMode) -> Result<Vec<String>, String> {
    request_page_for_session(rows, mode, None).await
}

/// Reads the People request page, optionally only the requests `session` raised. Rows carry
/// no provenance, so the workspace term passes them through.
async fn request_page_for_session(
    rows: PageRows,
    mode: PageMode,
    session: Option<&str>,
) -> Result<Vec<String>, String> {
    seeded(rows)
        .await
        .read_first_column(
            REQUEST_PAGE,
            &[
                Text(ORGANIZATION),
                Text(""),
                Integer(1),
                Text(CUTOFF),
                Integer(mode.flag()),
                Integer(10),
                Null,
                session.map_or(Null, Text),
                Text(""),
            ],
        )
        .await
}

/// Reads the fixed organization's People destination page from the start.
async fn people_page(rows: PageRows, mode: PageMode) -> Result<Vec<String>, String> {
    seeded(rows)
        .await
        .read_first_column(
            PEOPLE_PAGE,
            &[
                Text(ORGANIZATION),
                Text(""),
                Text(CUTOFF),
                Integer(mode.flag()),
                Integer(10),
            ],
        )
        .await
}

/// Waiting request 1 listed beside request 2 with `excluded_destination`.
fn waiting_beside(
    listed_destination: SeededDestination,
    excluded_request: SeededRequest,
    excluded_destination: SeededDestination,
) -> PageRows {
    PageRows {
        listed: (SeededRequest::waiting(1), listed_destination),
        excluded: (excluded_request, excluded_destination),
    }
}

fn session_rows_beside(destination: SeededDestination) -> PageRows {
    waiting_beside(
        SeededDestination::parent(1, 1),
        SeededRequest::waiting(2),
        destination,
    )
}

fn people_rows_beside(destination: SeededDestination) -> PageRows {
    waiting_beside(
        SeededDestination::people(1, 1),
        SeededRequest::waiting(2),
        destination,
    )
}

#[tokio::test]
async fn session_page_skips_a_destination_filed_under_another_organization() {
    // Arrange
    let rows = session_rows_beside(SeededDestination {
        organization: OTHER_ORGANIZATION,
        ..SeededDestination::parent(2, 2)
    });

    // Act
    let page = session_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the session page listed a destination filed under another organization"
    );
}

#[tokio::test]
async fn session_page_skips_a_request_filed_under_another_organization() {
    // Arrange
    let rows = waiting_beside(
        SeededDestination::parent(1, 1),
        SeededRequest {
            organization: OTHER_ORGANIZATION,
            ..SeededRequest::waiting(2)
        },
        SeededDestination::parent(2, 2),
    );

    // Act
    let page = session_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the session page listed a request filed under another organization"
    );
}

#[tokio::test]
async fn session_page_skips_a_people_destination_naming_the_session() {
    // Arrange
    let rows = session_rows_beside(SeededDestination {
        kind: "people",
        ..SeededDestination::parent(2, 2)
    });

    // Act
    let page = session_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the session page listed a People destination that names the session"
    );
}

#[tokio::test]
async fn session_page_skips_a_destination_on_another_machine() {
    // Arrange
    let rows = session_rows_beside(SeededDestination {
        machine: Some(OTHER_MACHINE),
        ..SeededDestination::parent(2, 2)
    });

    // Act
    let page = session_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the session page listed a destination naming the session on another machine"
    );
}

#[tokio::test]
async fn session_page_skips_a_destination_under_another_enrollment() {
    // Arrange
    let rows = session_rows_beside(SeededDestination {
        enrollment: Some(OTHER_ENROLLMENT),
        ..SeededDestination::parent(2, 2)
    });

    // Act
    let page = session_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the session page listed a destination naming the session under another enrollment"
    );
}

#[tokio::test]
async fn session_page_skips_another_sessions_destination() {
    // Arrange
    let rows = session_rows_beside(SeededDestination {
        session: Some(OTHER_SESSION),
        ..SeededDestination::parent(2, 2)
    });

    // Act
    let page = session_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the session page listed another session's destination"
    );
}

#[tokio::test]
async fn session_expired_page_skips_a_waiting_request() {
    // Arrange
    let rows = PageRows {
        listed: (SeededRequest::expired(1), SeededDestination::parent(1, 1)),
        excluded: (SeededRequest::waiting(2), SeededDestination::parent(2, 2)),
    };

    // Act
    let page = session_page(rows, PageMode::Expired).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the expired session page listed a request that has not ended"
    );
}

#[tokio::test]
async fn session_visible_page_skips_an_ending_past_its_cutoff() {
    // Arrange
    let rows = waiting_beside(
        SeededDestination::parent(1, 1),
        SeededRequest::expired(2),
        SeededDestination::parent(2, 2),
    );

    // Act
    let page = session_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the visible session page listed an ending past its cutoff"
    );
}

#[tokio::test]
async fn request_page_skips_another_organizations_request() {
    // Arrange
    let rows = waiting_beside(
        SeededDestination::people(1, 1),
        SeededRequest {
            organization: OTHER_ORGANIZATION,
            ..SeededRequest::waiting(2)
        },
        SeededDestination {
            organization: OTHER_ORGANIZATION,
            ..SeededDestination::people(2, 2)
        },
    );

    // Act
    let page = request_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the People request page listed another organization's request"
    );
}

#[tokio::test]
async fn request_page_for_one_session_skips_another_sessions_request() {
    // Arrange: request 2 differs from request 1 only in the session that raised it.
    let rows = || {
        waiting_beside(
            SeededDestination::people(1, 1),
            SeededRequest {
                holder_session: OTHER_SESSION,
                ..SeededRequest::waiting(2)
            },
            SeededDestination::people(2, 2),
        )
    };

    // Act
    let scoped = request_page_for_session(rows(), PageMode::Visible, Some(SESSION)).await;
    let unscoped = request_page_for_session(rows(), PageMode::Visible, None).await;
    let unknown = request_page_for_session(
        rows(),
        PageMode::Visible,
        Some("019b5000-0000-7000-8000-00000000e0ff"),
    )
    .await;

    // Assert
    assert_eq!(
        scoped,
        Ok(vec![row_id(1)]),
        "the People request page for one session listed another session's request"
    );
    assert_eq!(unscoped, Ok(vec![row_id(2), row_id(1)]));
    assert_eq!(unknown, Ok(Vec::new()));
}

#[tokio::test]
async fn request_expired_page_skips_a_waiting_request() {
    // Arrange
    let rows = PageRows {
        listed: (SeededRequest::expired(1), SeededDestination::people(1, 1)),
        excluded: (SeededRequest::waiting(2), SeededDestination::people(2, 2)),
    };

    // Act
    let page = request_page(rows, PageMode::Expired).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the expired People request page listed a request that has not ended"
    );
}

#[tokio::test]
async fn request_visible_page_skips_an_ending_past_its_cutoff() {
    // Arrange
    let rows = waiting_beside(
        SeededDestination::people(1, 1),
        SeededRequest::expired(2),
        SeededDestination::people(2, 2),
    );

    // Act
    let page = request_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the visible People request page listed an ending past its cutoff"
    );
}

#[tokio::test]
async fn people_page_skips_a_destination_filed_under_another_organization() {
    // Arrange
    let rows = people_rows_beside(SeededDestination {
        organization: OTHER_ORGANIZATION,
        ..SeededDestination::people(2, 2)
    });

    // Act
    let page = people_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the People page listed a destination filed under another organization"
    );
}

#[tokio::test]
async fn people_page_skips_a_parent_session_destination() {
    // Arrange
    let rows = people_rows_beside(SeededDestination::parent(2, 2));

    // Act
    let page = people_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the People page listed a parent-session destination"
    );
}

#[tokio::test]
async fn people_page_skips_a_request_filed_under_another_organization() {
    // Arrange
    let rows = waiting_beside(
        SeededDestination::people(1, 1),
        SeededRequest {
            organization: OTHER_ORGANIZATION,
            ..SeededRequest::waiting(2)
        },
        SeededDestination::people(2, 2),
    );

    // Act
    let page = people_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the People page listed a request filed under another organization"
    );
}

#[tokio::test]
async fn people_expired_page_skips_a_waiting_request() {
    // Arrange
    let rows = PageRows {
        listed: (SeededRequest::expired(1), SeededDestination::people(1, 1)),
        excluded: (SeededRequest::waiting(2), SeededDestination::people(2, 2)),
    };

    // Act
    let page = people_page(rows, PageMode::Expired).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the expired People page listed a request that has not ended"
    );
}

#[tokio::test]
async fn people_visible_page_skips_an_ending_past_its_cutoff() {
    // Arrange
    let rows = waiting_beside(
        SeededDestination::people(1, 1),
        SeededRequest::expired(2),
        SeededDestination::people(2, 2),
    );

    // Act
    let page = people_page(rows, PageMode::Visible).await;

    // Assert
    assert_eq!(
        page,
        Ok(vec![row_id(1)]),
        "the visible People page listed an ending past its cutoff"
    );
}
