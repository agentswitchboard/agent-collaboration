//! Ordinary request admission from the signed Host's persisted session fixture.
use super::{CentralSessionId, CollaborationClient, MachineLinkFixture, SESSION};

pub(super) async fn assert_persisted_request_admitted(
    client: &CollaborationClient,
    central: &MachineLinkFixture,
    central_id: &CentralSessionId,
) {
    let cadence = client
        .notice_cadence_set(
            switchboard_coordination_ports::notice_tools::NoticeCadenceSetArguments {
                caller_session_id: SESSION.parse().unwrap(),
                cadence: workspace_model::central_mail::NoticeCadence::M25,
                request_id: None,
            },
        )
        .await
        .unwrap();
    assert!(
        cadence.result.succeeded(),
        "persisted session's ordinary mail request was refused: {cadence:?}"
    );
    let stored = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(central_storage::Statement {
            sql: "SELECT notice_cadence FROM actor_identities WHERE actor_id=?",
            args: vec![central_storage::SqlValue::Text(central_id.to_string())],
        })
        .await
        .unwrap();
    assert_eq!(
        stored.rows,
        vec![vec![central_storage::SqlValue::Text("m25".into())]]
    );
}
