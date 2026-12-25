# outbound-tls-peer-test-support tests

No integration or e2e target. The hello parser's unit tests live beside it in
`src/handshake_records_test.rs`: a retry transcript (two `ClientHello`s, a
marked `HelloRetryRequest`, a final `ServerHello`), a hello split across
records, an ordinary random that is not a retry, and encrypted or truncated
records that yield no hello.

`src/key_exchange_matrix_test.rs` covers the required P-256 retry for a fresh
client, immediate P-256 selection on reconnect, and both error reasons when
a later handshake matches neither path.

The peers themselves are exercised by every dialer matrix that uses them,
starting with `switchboard-outbound-tls`'s `key_exchange_preference`.
