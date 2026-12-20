# Portable protocols, key custody and session lifecycle

For each changed path, identify who supplies the runtime dependency, who consumes the bytes and what happens when the dependency fails. Use [verification and hygiene](verification-and-hygiene.md) for the supporting receipts.

## 1. Shared protocol and DTO dependencies (D175)

- Trace the normal and build graph from the actual iOS, Linux, macOS or `wasm32-unknown-unknown` consumer. Inspect `central-link-protocol`, `fleet-identity-protocol`, `workspace-ids`, `workspace-capability-ticket`, `switchboard-session-payloads`, `switchboard-session-calls`, `approval-request-protocol`, `fleet-rpc` and `state-machine-core` for new runtime edges. A host-only workspace build cannot prove portability.
- Keep wire types and decisions independent of Keychain, sockets and filesystem APIs. Pass in timestamps and IDs. Inspect `Uuid::now_v7()`, unified `uuid` features (`rng`, `v7`) and default `chrono` clock dependencies (`iana-time-zone`, `core-foundation-sys`). Keep parsing separate from generation at the composition root.
- Follow `workspace-model` imports through dependencies. Reject new paths from shared protocols to `agent-automation`, `jiff-tzdb`, `croner`, `message-board` or `petgraph`. Require evidence that the platform consumes only the wire and decision types it needs.

## 2. Broker, secret store and person link

- Trace `switchboard-router-broker`, `switchboard-local-peer-auth`, `codex-router-secret-store` and `central-person-link-client` to their macOS and Linux adapters. Check credential minting, storage, key custody, refresh locks, DPoP signers and peer authentication through injected traits. Exercise unavailable storage separately from missing login. Reject an unconditional `None` to `LoginRequired` mapping that prevents recovery.
- Follow the verification key in `peer_authentication.rs` into the production build. Reject an unprovisioned `None` release key. Require a valid peer to succeed and the wrong signer to fail with the release features.
- For BD1, inspect `keychain-test-guard`, CLI registration and `-test-support` dependencies. Require architecture and registration checks under the actual consumer features. A workspace test can unify a test-only feature and hide a missing production API.

## 3. Signing, tickets and TLS (D130)

Trace every changed manifest, signature, key, ticket, JWT, TLS or digest path through creation and verification. Check both direct and transitive dependencies.

- Reject new internal `ED25519`, `Ed25519KeyPair`, `ed25519`, `ECDSA_P256`, `ECDSA_P384`, ES256, RSA and `SHA256` signing or integrity digests. The Ed25519 and SHA-256 in `switchboard-router-broker`'s `cdhash_manifest.rs` are debt pending ML-DSA-65 replacement. Reject reuse or expansion. Exclude ML-KEM-512 and SLH-DSA.
- Require ML-DSA-65 (`ML_DSA_65`, `aws-lc-rs` `PqdsaKeyPair`), empty context, explicit `alg` and `kid`, and 32-byte FIPS 204 seeds. Require `Zeroizing` buffers and check for plaintext in PEM files, SQLite, WAL, SHM and backups. Verify SHA-512, HKDF-SHA512 and HMAC-SHA512, with constant-time `hmac::verify` for MACs.
- Check Central's 99-byte AES-256-GCM signing-seed envelope. Changing header or row identity must fail AAD validation. Preserve existing XChaCha20-Poly1305 stores. Keep `FleetRegistryObject` (`FLEET_REGISTRY`) outside the organization store. After rotation, check the monotonic in-store `kek_floor` rejects an old writer with `StaleKekWriter` on Tokio and Cloudflare.
- Verify the expiry watermark commits before signing. Revoke during signing and check the post-sign recheck withholds release on revocation or less than 60 seconds remaining. Exercise limits and one byte over for ticket (16,384 B) and DPoP header (12,288 B).
- Require a single process-wide rustls provider with `aws-lc-rs` and `prefer-post-quantum`, TLS 1.3 and `PreinstalledProviderConflict` on a foreign provider. Trace `opentelemetry-otlp` and `reqwest-rustls` features. Reject `ring` and `aws-lc-fips-sys` in production normal and build graphs. Inspect the Worker WASM bundle for forbidden rustls, ring and aws-lc dependencies.
- For native outbound TLS changes (R11, `crates/switchboard-outbound-tls/src/lib.rs`), exercise each affected dialer against controlled peers. Record the negotiated group and successful exchange. Require `X25519MLKEM768` when offered and preserve `X25519` and `secp256r1` (P-256) through HelloRetryRequest for classical-only peers. With fresh client state and a P-256-only server, observe HelloRetryRequest at the server and successful `secp256r1` negotiation. Provider setup alone cannot prove this. This key exchange policy grants no signing exception and never relaxes gateway daemon pin checks.

Require an exact match for each signing or digest exception. D169 confines ES256/P-256 to Apple Safari/APNs and W3C Web Push VAPID and RFC 8291 with hybrid TLS, a 5–15 minute per-push JWT, a compile-time payload allowlist excluding secrets and a metadata table for key and algorithm rotation. Limit external SHA-256 to the prescribed fields in PKCE S256, DPoP `jkt` and `ath`, TOTP and WebAuthn, or the macOS SecCode CDHash digest itself. Confine pre-PQ2 compatibility to tracked `fleet-signin` and owner CLI DPoP paths until cutover.

## 4. Joined lifecycle and rollout

- Follow `enforce_mcp_session_auth` when SQLite fails to open. With enforcement enabled and the port absent, require refusal. Reject checks gated on `Option<Port>::is_some()`. Exercise unauthenticated create and fork on `codex-acp.sock` and check an unenrolled Host cannot fall back to local creation.
- Start ACP `session/new` with synchronous HTTP MCP preload. Check `initialize` and `tools/list` can finish while binding is pending. Follow the managed Sidekick token through CLI lookup in `caller_token.rs`. Interrupt the link or key store and restart. Require retryable classification and durable reconciliation of pending admission.
- Inspect `mac_call_capabilities.rs` variants and operator-socket `deny_unknown_fields` with both versions of the peer. Require a mixed-version exchange and a Central-before-Homebrew release sequence that keeps older clients connected.
- In SQLite recovery, decode strict variants instead of branching on strings such as `"codex-local"`. Corrupt one row and verify other sessions recover. Advance the same `RuntimeClock` instance used by fixture setup, consumers and callbacks. Equal initial timestamps can hide a second clock.
- Repoint each existing behavior test to its replacement or cite explicit owner retirement. Compare CLI refusals, versions, approval origins, `.agents/skills/**`, `agent-skills/**` and `docs/agent-guidance/**` with target `--help`. Flag instructions recommending the retired top-level `board` subcommand or stale approval origins. Inspect any skill drift check present on the target alongside that manual comparison.
