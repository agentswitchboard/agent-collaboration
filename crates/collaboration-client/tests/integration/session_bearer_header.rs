//! A caller session's Hop 1 bearer token reaches the API as exactly one
//! `Authorization: Bearer <token>` header, on the client and on carrier access alike.
use collaboration_client::{
    CollaborationAccess, CollaborationClient, ConversationClient,
    interactive_session_token::Zeroizing,
    protocol::{EndpointRef, UuidIdentity},
};

use crate::scripted_api::{SCRIPTED_SERVICE_ID, ScriptedApi};

const TOKEN: &str = "sb_mcp_session_bearer_header_proof";

#[tokio::test]
async fn client_with_bearer_token_presents_it_on_every_call() {
    // Arrange
    let (api, mut calls) = ScriptedApi::start().unwrap();
    let client = CollaborationClient::connect(api.directory(), "bearer-proof", "1")
        .await
        .unwrap()
        .with_bearer_token(Zeroizing::new(TOKEN.to_owned()));

    // Act: two calls, so a header attached only once would be caught.
    for _ in 0..2 {
        let observed = async {
            let call = calls.next().await.unwrap();
            let authorization = call.authorization.clone();
            call.lose_response();
            authorization
        };
        let (_lost, authorization) = tokio::join!(client.list_endpoints(), observed);

        // Assert
        assert_eq!(authorization, vec![format!("Bearer {TOKEN}")]);
    }
}

#[tokio::test]
async fn client_without_bearer_token_sends_no_authorization() {
    // Arrange
    let (api, mut calls) = ScriptedApi::start().unwrap();
    let client = CollaborationClient::connect(api.directory(), "unproven-proof", "1")
        .await
        .unwrap();

    // Act
    let observed = async {
        let call = calls.next().await.unwrap();
        let authorization = call.authorization.clone();
        call.lose_response();
        authorization
    };
    let (_lost, authorization) = tokio::join!(client.list_endpoints(), observed);

    // Assert
    assert!(authorization.is_empty(), "{authorization:?}");
}

#[tokio::test]
async fn carrier_access_with_bearer_token_presents_it_to_the_api() {
    // Arrange
    let (api, mut calls) = ScriptedApi::start().unwrap();
    let access =
        CollaborationAccess::api_with_bearer_token(api.directory(), Zeroizing::new(TOKEN.into()));
    let endpoint = EndpointRef {
        service_id: UuidIdentity::try_from(SCRIPTED_SERVICE_ID.to_owned()).unwrap(),
        endpoint_id: "claude-local".to_owned().try_into().unwrap(),
    };

    // Act: the conversation client's first API call reads the endpoint directory.
    let observed = async {
        let call = calls.next().await.unwrap();
        assert_eq!(call.tool, "endpoints_list");
        let authorization = call.authorization.clone();
        call.lose_response();
        authorization
    };
    let (connected, authorization) =
        tokio::join!(ConversationClient::connect(&access, &endpoint), observed);

    // Assert
    assert!(connected.is_err(), "the lost response cannot connect");
    assert_eq!(authorization, vec![format!("Bearer {TOKEN}")]);
}

#[tokio::test]
async fn token_the_served_api_cannot_authenticate_is_refused_by_name() {
    // Arrange: a served API with no session authenticator refuses every bearer token with 401.
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let application = collaboration_service::ApplicationFixture::new(
        "00000000-0000-4000-8000-000000000001",
        "00000000-0000-4000-8000-000000000002",
    )
    .unwrap()
    .build();
    let served =
        collaboration_mcp::test_support::ServedCollaborationApi::start(root.path(), application)
            .unwrap();
    let client = CollaborationClient::connect(root.path(), "bearer-refusal", "1")
        .await
        .unwrap()
        .with_bearer_token(Zeroizing::new(TOKEN.to_owned()));

    // Act
    let refused = client.list_endpoints().await;

    // Assert
    assert!(
        matches!(
            &refused,
            Err(collaboration_client::ClientError::Protocol(message))
                if message.starts_with("API refused the session bearer token")
                    && !message.contains(TOKEN)
        ),
        "{refused:?}"
    );
    served.stop().await.unwrap();
}
