# outbound-tls-peer-test-support tests

No integration or e2e target. The hello parser's unit tests live beside it in
`src/handshake_records_test.rs`: a retry transcript (two `ClientHello`s, a
marked `HelloRetryRequest`, a final `ServerHello`), a hello split across
records, an ordinary random that is not a retry, and encrypted or truncated
records that yield no hello. The peers themselves are exercised by every
dialer matrix that uses them, starting with `switchboard-outbound-tls`'s
`key_exchange_preference`.
