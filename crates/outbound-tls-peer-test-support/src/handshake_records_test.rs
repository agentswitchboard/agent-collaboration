use super::{HELLO_RETRY_REQUEST_RANDOM, HandshakeTranscript};
use rustls::NamedGroup;

fn extension(extension_type: u16, body: &[u8]) -> Vec<u8> {
    let mut bytes = extension_type.to_be_bytes().to_vec();
    bytes.extend_from_slice(&u16::try_from(body.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(body);
    bytes
}

fn client_hello(supported: &[u16], shares: &[(u16, usize)]) -> Vec<u8> {
    let mut groups = Vec::new();
    for group in supported {
        groups.extend_from_slice(&group.to_be_bytes());
    }
    let mut supported_groups = u16::try_from(groups.len()).unwrap().to_be_bytes().to_vec();
    supported_groups.extend_from_slice(&groups);
    let mut share_list = Vec::new();
    for (group, length) in shares {
        share_list.extend_from_slice(&group.to_be_bytes());
        share_list.extend_from_slice(&u16::try_from(*length).unwrap().to_be_bytes());
        share_list.extend(std::iter::repeat_n(0xAB, *length));
    }
    let mut key_share = u16::try_from(share_list.len())
        .unwrap()
        .to_be_bytes()
        .to_vec();
    key_share.extend_from_slice(&share_list);
    let mut extensions = extension(0x000a, &supported_groups);
    extensions.extend(extension(0x0033, &key_share));
    let mut body = vec![0x03, 0x03];
    body.extend([0x11; 32]);
    body.extend([0, 0, 2, 0x13, 0x01, 1, 0]);
    body.extend_from_slice(&u16::try_from(extensions.len()).unwrap().to_be_bytes());
    body.extend(extensions);
    handshake_message(1, &body)
}

fn server_hello(random: [u8; 32], selected: u16) -> Vec<u8> {
    let extensions = extension(0x0033, &selected.to_be_bytes());
    let mut body = vec![0x03, 0x03];
    body.extend(random);
    body.extend([0, 0x13, 0x01, 0]);
    body.extend_from_slice(&u16::try_from(extensions.len()).unwrap().to_be_bytes());
    body.extend(extensions);
    handshake_message(2, &body)
}

fn handshake_message(message_type: u8, body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(body.len()).unwrap().to_be_bytes();
    let mut message = vec![message_type, length[1], length[2], length[3]];
    message.extend_from_slice(body);
    message
}

fn record(content_type: u8, fragment: &[u8]) -> Vec<u8> {
    let mut bytes = vec![content_type, 0x03, 0x03];
    bytes.extend_from_slice(&u16::try_from(fragment.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(fragment);
    bytes
}

#[test]
fn a_retry_reads_both_client_hellos_and_the_marked_server_hello() {
    let first = client_hello(&[0x11ec, 0x001d, 0x0017], &[(0x11ec, 1216), (0x001d, 32)]);
    let second = client_hello(&[0x11ec, 0x001d, 0x0017], &[(0x0017, 65)]);
    let mut from_client = record(22, &first);
    from_client.extend(record(20, &[1]));
    from_client.extend(record(22, &second));
    from_client.extend(record(23, &[0xEE; 40]));
    let mut from_server = record(22, &server_hello(HELLO_RETRY_REQUEST_RANDOM, 0x0017));
    from_server.extend(record(20, &[1]));
    from_server.extend(record(22, &server_hello([0x22; 32], 0x0017)));
    from_server.extend(record(23, &[0xEE; 40]));

    let transcript = HandshakeTranscript::from_connection_bytes(&from_client, &from_server);

    assert_eq!(transcript.client_hellos.len(), 2);
    assert_eq!(
        transcript.client_hellos[0].key_share_groups,
        [NamedGroup::X25519MLKEM768, NamedGroup::X25519]
    );
    assert_eq!(
        transcript.client_hellos[1].key_share_groups,
        [NamedGroup::secp256r1]
    );
    assert_eq!(
        transcript.client_hellos[0].supported_groups,
        [
            NamedGroup::X25519MLKEM768,
            NamedGroup::X25519,
            NamedGroup::secp256r1
        ]
    );
    assert_eq!(transcript.hello_retry_request_count(), 1);
    assert!(transcript.server_hellos[0].is_hello_retry_request);
    assert!(!transcript.server_hellos[1].is_hello_retry_request);
    assert_eq!(
        transcript.server_hellos[1].selected_group,
        Some(NamedGroup::secp256r1)
    );
}

#[test]
fn a_hello_split_across_records_is_reassembled() {
    let hello = client_hello(&[0x11ec], &[(0x11ec, 1216)]);
    let (head, tail) = hello.split_at(300);
    let mut from_client = record(22, head);
    from_client.extend(record(22, tail));

    let transcript = HandshakeTranscript::from_connection_bytes(&from_client, &[]);

    assert_eq!(transcript.client_hellos.len(), 1);
    assert_eq!(
        transcript.client_hellos[0].key_share_groups,
        [NamedGroup::X25519MLKEM768]
    );
}

#[test]
fn a_server_hello_with_an_ordinary_random_is_not_a_retry() {
    let mut random = HELLO_RETRY_REQUEST_RANDOM;
    random[31] ^= 1;
    let from_server = record(22, &server_hello(random, 0x0017));

    let transcript = HandshakeTranscript::from_connection_bytes(&[], &from_server);

    assert_eq!(transcript.server_hellos.len(), 1);
    assert_eq!(transcript.hello_retry_request_count(), 0);
}

#[test]
fn encrypted_and_truncated_records_contribute_no_hellos() {
    let hello = client_hello(&[0x001d], &[(0x001d, 32)]);
    let mut from_client = record(23, &hello);
    let truncated = record(22, &hello);
    from_client.extend_from_slice(&truncated[..truncated.len() - 1]);

    let transcript = HandshakeTranscript::from_connection_bytes(&from_client, &[]);

    assert!(transcript.client_hellos.is_empty());
}
