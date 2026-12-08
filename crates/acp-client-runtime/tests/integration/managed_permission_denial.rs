//! Why the Router's in-folder allowance did not allow a request, as the
//! managed refusal reports it over a real ACP peer (design 2.1, 2.2).

#![expect(
    clippy::expect_used,
    reason = "A test fixture with missing wire evidence must fail immediately."
)]

use crate::owner_permission_modes::Fixture;
use acp_client_runtime::ExternalProviderApprovalRefusalReason;
use serde_json::json;
use session_event_model::{
    PermissionDenialDetail, PermissionDenialReason,
    managed_interaction_refusal::ManagedInteractionRefusal,
};
use std::path::Path;

/// A `kind` request for `path` refused for `reason`: the reply is the plain
/// ACP cancel, the turn is cancelled, and the refusal's detail names the
/// tool, the fixture's title, the path and, under a grant, its folders.
async fn assert_refused_naming(
    fixture: &Fixture,
    session: &str,
    kind: &str,
    path: &Path,
    reason: PermissionDenialReason,
) {
    let (outcome, cancellation) = fixture
        .prompt_tool(session, kind, path)
        .await
        .expect("the prompt reaches its terminal response");
    assert_eq!(
        fixture.last_permission_reply(session),
        json!({"outcome":{"outcome":"cancelled"}}),
    );
    let folders = match reason {
        PermissionDenialReason::NoInFolderGrant => Vec::new(),
        _ => [&fixture.project, &fixture.scratch]
            .map(|folder| folder.display().to_string())
            .to_vec(),
    };
    assert_eq!(
        outcome.permission_refusal_reason,
        Some(ExternalProviderApprovalRefusalReason::Managed {
            refusal: ManagedInteractionRefusal::ApprovalsUnavailableOnBuild,
            permission_denial: Some(PermissionDenialDetail::new(
                reason,
                Some(kind.to_owned()),
                Some("Fixture action"),
                vec![path.display().to_string()],
                folders,
            )),
        }),
    );
    assert!(
        cancellation.is_cancelled(),
        "the managed port cancels the refused turn"
    );
}

/// Oracle: design 2.1 and 2.2, in auto a search inside the folders is
/// allowed once over the real wire like a read, and an edit or a search
/// outside them is refused `pathOutsideWorkRoots`, naming the path and the
/// folders it was checked against.
#[tokio::test]
async fn in_auto_a_search_takes_the_file_rule_and_an_outside_path_is_named() {
    // Arrange
    let fixture = Fixture::start_managed("claude", &[]).await;
    let session = fixture
        .create("auto")
        .await
        .expect("created in Auto")
        .provider_session_id;
    let outside = fixture
        .scratch
        .parent()
        .expect("scratch parent")
        .join("other.txt");

    // Act and assert: an in-folder search is allowed once.
    let (searched, _) = fixture
        .prompt_tool(&session, "search", &fixture.project)
        .await
        .expect("the search prompt reaches its terminal response");
    assert_eq!(
        fixture.last_permission_reply(&session),
        json!({"outcome":{"outcome":"selected","optionId":"allow"}}),
        "an in-folder search selects allow-once"
    );
    assert_eq!(searched.permission_refusal_reason, None);

    // Act and assert: outside edits and searches are refused, naming why.
    for kind in ["edit", "search"] {
        assert_refused_naming(
            &fixture,
            &session,
            kind,
            &outside,
            PermissionDenialReason::PathOutsideWorkRoots,
        )
        .await;
    }
    fixture.client.shutdown().await;
}

/// Oracle: design 2.2, a session outside the Router's auto has no in-folder
/// grant, so even an edit inside its scratch folder is refused
/// `noInFolderGrant`, naming the path and no folders.
#[tokio::test]
async fn outside_auto_an_in_folder_edit_is_refused_with_no_in_folder_grant() {
    // Arrange
    let fixture = Fixture::start_managed("claude", &[]).await;
    let session = fixture
        .create("default")
        .await
        .expect("created in default")
        .provider_session_id;

    // Act and assert
    assert_refused_naming(
        &fixture,
        &session,
        "edit",
        &fixture.scratch.join("note.txt"),
        PermissionDenialReason::NoInFolderGrant,
    )
    .await;
    fixture.client.shutdown().await;
}
