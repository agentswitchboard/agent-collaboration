use super::operator_peer_is_owner;

#[tokio::test]
async fn a_connection_from_this_user_is_the_owner() {
    let (accepted, _client) = tokio::net::UnixStream::pair().unwrap();

    assert!(operator_peer_is_owner(&accepted));
}
