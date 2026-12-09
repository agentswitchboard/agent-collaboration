//! Reads the plaintext TLS 1.3 hello messages out of one connection's raw bytes.
//!
//! In TLS 1.3 every `ClientHello`, `HelloRetryRequest` and `ServerHello` travels in
//! plaintext handshake records (content type 22); everything after the
//! `ServerHello` is encrypted (content type 23). So the hellos of one connection
//! are exactly the handshake messages in its type-22 records, in order.

use rustls::NamedGroup;

const HANDSHAKE_RECORD: u8 = 22;
const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
const SUPPORTED_GROUPS_EXTENSION: u16 = 0x000a;
const KEY_SHARE_EXTENSION: u16 = 0x0033;

/// The fixed `ServerHello.random` that marks a HelloRetryRequest (RFC 8446 §4.1.3).
pub const HELLO_RETRY_REQUEST_RANDOM: [u8; 32] = [
    0xCF, 0x21, 0xAD, 0x74, 0xE5, 0x9A, 0x61, 0x11, 0xBE, 0x1D, 0x8C, 0x02, 0x1E, 0x65, 0xB8, 0x91,
    0xC2, 0xA2, 0x11, 0x16, 0x7A, 0xBB, 0x8C, 0x5E, 0x07, 0x9E, 0x09, 0xE2, 0xC8, 0xA8, 0x33, 0x9C,
];

/// What a client offered in one `ClientHello`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientHelloSummary {
    /// Groups the client sent a key share for, in its order.
    pub key_share_groups: Vec<NamedGroup>,
    /// Groups the client said it supports, in its preference order.
    pub supported_groups: Vec<NamedGroup>,
}

/// What the server answered in one `ServerHello` or `HelloRetryRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerHelloSummary {
    /// Whether `random` was the HelloRetryRequest marker.
    pub is_hello_retry_request: bool,
    /// The group named in the server's `key_share` extension.
    pub selected_group: Option<NamedGroup>,
}

/// The hellos of one connection, in the order each side sent them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HandshakeTranscript {
    /// Every `ClientHello` the client sent.
    pub client_hellos: Vec<ClientHelloSummary>,
    /// Every `ServerHello` (retry requests included) the server sent.
    pub server_hellos: Vec<ServerHelloSummary>,
}

impl HandshakeTranscript {
    /// Reads the hellos from the bytes each side sent on one connection.
    ///
    /// Trailing incomplete records or messages are ignored; a malformed hello is
    /// left out, which makes any assertion that needs it fail.
    #[must_use]
    pub fn from_connection_bytes(from_client: &[u8], from_server: &[u8]) -> Self {
        let client_hellos = handshake_messages(from_client)
            .into_iter()
            .filter(|(message_type, _)| *message_type == CLIENT_HELLO)
            .filter_map(|(_, body)| parse_client_hello(&body))
            .collect();
        let server_hellos = handshake_messages(from_server)
            .into_iter()
            .filter(|(message_type, _)| *message_type == SERVER_HELLO)
            .filter_map(|(_, body)| parse_server_hello(&body))
            .collect();
        Self {
            client_hellos,
            server_hellos,
        }
    }

    /// The number of HelloRetryRequests the server sent.
    #[must_use]
    pub fn hello_retry_request_count(&self) -> usize {
        self.server_hellos
            .iter()
            .filter(|hello| hello.is_hello_retry_request)
            .count()
    }
}

/// Concatenates the fragments of all handshake records and splits them into
/// `(message type, body)` pairs.
fn handshake_messages(stream: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut handshake_bytes = Vec::new();
    let mut records = ByteReader::new(stream);
    while let Some(header) = records.take(5) {
        let mut header = ByteReader::new(header);
        let (Some(content_type), Some(_version), Some(length)) =
            (header.u8(), header.u16(), header.u16())
        else {
            break;
        };
        let Some(fragment) = records.take(usize::from(length)) else {
            break;
        };
        if content_type == HANDSHAKE_RECORD {
            handshake_bytes.extend_from_slice(fragment);
        }
    }
    let mut messages = Vec::new();
    let mut reader = ByteReader::new(&handshake_bytes);
    while let (Some(message_type), Some(length)) = (reader.u8(), reader.u24()) {
        let Some(body) = reader.take(length) else {
            break;
        };
        messages.push((message_type, body.to_vec()));
    }
    messages
}

fn parse_client_hello(body: &[u8]) -> Option<ClientHelloSummary> {
    let mut reader = ByteReader::new(body);
    reader.take(2 + 32)?;
    let session_id_length = reader.u8()?;
    reader.take(usize::from(session_id_length))?;
    let cipher_suites_length = reader.u16()?;
    reader.take(usize::from(cipher_suites_length))?;
    let compression_length = reader.u8()?;
    reader.take(usize::from(compression_length))?;
    let mut summary = ClientHelloSummary {
        key_share_groups: Vec::new(),
        supported_groups: Vec::new(),
    };
    for (extension_type, extension) in extensions(&mut reader)? {
        let mut extension = ByteReader::new(extension);
        match extension_type {
            SUPPORTED_GROUPS_EXTENSION => {
                let list_length = extension.u16()?;
                let mut list = ByteReader::new(extension.take(usize::from(list_length))?);
                while let Some(group) = list.u16() {
                    summary.supported_groups.push(NamedGroup::from(group));
                }
            }
            KEY_SHARE_EXTENSION => {
                let shares_length = extension.u16()?;
                let mut shares = ByteReader::new(extension.take(usize::from(shares_length))?);
                while let Some(group) = shares.u16() {
                    let share_length = shares.u16()?;
                    shares.take(usize::from(share_length))?;
                    summary.key_share_groups.push(NamedGroup::from(group));
                }
            }
            _ => {}
        }
    }
    Some(summary)
}

fn parse_server_hello(body: &[u8]) -> Option<ServerHelloSummary> {
    let mut reader = ByteReader::new(body);
    reader.take(2)?;
    let random = reader.take(32)?;
    let session_id_length = reader.u8()?;
    reader.take(usize::from(session_id_length))?;
    reader.take(2 + 1)?;
    let mut selected_group = None;
    for (extension_type, extension) in extensions(&mut reader)? {
        if extension_type == KEY_SHARE_EXTENSION {
            selected_group = ByteReader::new(extension).u16().map(NamedGroup::from);
        }
    }
    Some(ServerHelloSummary {
        is_hello_retry_request: random == HELLO_RETRY_REQUEST_RANDOM,
        selected_group,
    })
}

fn extensions<'bytes>(reader: &mut ByteReader<'bytes>) -> Option<Vec<(u16, &'bytes [u8])>> {
    let extensions_length = reader.u16()?;
    let mut extensions = ByteReader::new(reader.take(usize::from(extensions_length))?);
    let mut parsed = Vec::new();
    while let Some(extension_type) = extensions.u16() {
        let length = extensions.u16()?;
        parsed.push((extension_type, extensions.take(usize::from(length))?));
    }
    Some(parsed)
}

/// Bounds-checked big-endian reads over a byte slice.
struct ByteReader<'bytes> {
    remaining: &'bytes [u8],
}

impl<'bytes> ByteReader<'bytes> {
    const fn new(bytes: &'bytes [u8]) -> Self {
        Self { remaining: bytes }
    }

    fn take(&mut self, length: usize) -> Option<&'bytes [u8]> {
        let (taken, rest) = self.remaining.split_at_checked(length)?;
        self.remaining = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn u16(&mut self) -> Option<u16> {
        let bytes: [u8; 2] = self.take(2)?.try_into().ok()?;
        Some(u16::from_be_bytes(bytes))
    }

    fn u24(&mut self) -> Option<usize> {
        let [high, middle, low]: [u8; 3] = self.take(3)?.try_into().ok()?;
        Some((usize::from(high) << 16) | (usize::from(middle) << 8) | usize::from(low))
    }
}

#[cfg(test)]
#[path = "handshake_records_test.rs"]
mod tests;
