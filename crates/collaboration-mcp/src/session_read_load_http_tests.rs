//! The session load tools on the real `/mcp/session` listener (`mac-cutover/DEL-15`, G6, G8,
//! G10): who may load a saved session, and what a load query reads back, over the same rig as
//! the read tools.

use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};

use super::{ReadRig, structured, ticket};
use crate::LOCAL_OWNER_PROOF_HEADER;
use crate::read_ticket_fixture::{OTHER_PERSON, OWNER, ReadTicketFixture};

fn load_arguments(rig: &ReadRig) -> Value {
    serde_json::to_value(switchboard_session_payloads::LoadRequest {
        side_lease_id: None,
        address: rig.session.address().clone(),
        operation_id: "019abcde-f001-7a23-8b45-6789abcdef99"
            .parse()
            .expect("operation id"),
    })
    .expect("load request")
}

/// G6, G8: a ticket alone never loads, the local owner alone never loads a workspace session,
/// and the owner with their own ticket is admitted. This listener's application has no
/// provider backend, so the admitted load cannot start and ends as an authorized
/// unavailable, addressed to the session (G8: a failed load is `StoreUnavailable`).
#[tokio::test]
async fn only_the_local_owner_with_their_ticket_loads_a_workspace_session() {
    let rig = ReadRig::open().await;
    let token = ReadTicketFixture::ticket(OWNER, 2);
    let proof = rig.owner_proof();
    let arguments = load_arguments(&rig);
    let refused = json!({"kind": "ending", "ending": {"kind": "refused"}});
    let (_, _, ticket_alone) = rig
        .call("session_read_load", &arguments, &[ticket(&token)])
        .await;
    assert_eq!(structured(&ticket_alone), refused, "{ticket_alone}");
    let (_, _, owner_alone) = rig
        .call(
            "session_read_load",
            &arguments,
            &[(AUTHORIZATION.as_str(), format!("LocalOwner {proof}"))],
        )
        .await;
    assert_eq!(structured(&owner_alone), refused, "{owner_alone}");
    let (_, _, admitted) = rig
        .call(
            "session_read_load",
            &arguments,
            &[ticket(&token), (LOCAL_OWNER_PROOF_HEADER, proof)],
        )
        .await;
    let reply = structured(&admitted);
    assert_eq!(reply["ending"]["kind"], "authorized", "{admitted}");
    assert_eq!(
        reply["ending"]["ending"]["kind"], "unavailable",
        "{admitted}"
    );
    assert_eq!(
        reply["ending"]["ending"]["reason"], "storeUnavailable",
        "{admitted}"
    );
}

/// A load query reads back only a load of this session: an operation the Router never ran is
/// the one refusal, the same bytes as a caller who may not read the session at all.
#[tokio::test]
async fn a_load_query_for_an_unknown_operation_is_the_one_refusal() {
    let rig = ReadRig::open().await;
    let mut query = load_arguments(&rig);
    query["operationId"] = json!("019abcde-f001-7a23-8b45-6789abcdef98");
    let owner = ReadTicketFixture::ticket(OWNER, 2);
    let other = ReadTicketFixture::ticket(OTHER_PERSON, 1);
    let known_reader = rig
        .call("session_read_load_query", &query, &[ticket(&owner)])
        .await;
    let outsider = rig
        .call("session_read_load_query", &query, &[ticket(&other)])
        .await;
    assert_eq!(
        structured(&known_reader.2),
        json!({"kind": "ending", "ending": {"kind": "refused"}})
    );
    assert_eq!(known_reader, outsider);
}
