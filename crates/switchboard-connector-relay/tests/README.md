This crate has no integration or e2e target: the public surface is one relay, whose journeys
through a real Host live in `crates/codex-router-host/tests/integration/v10_session_read_serving/connector_relay.rs`.

Sibling unit tests cover the relay with a scripted Mac, sign-in and Portal on a manual clock
(`connector_relay_test`, with a property over ends, runs, renewals and calls in any order), and
both HTTPS dialers against stand-in servers on loopback TLS, including the key exchange matrix
(`https_connector_portal_test`).
