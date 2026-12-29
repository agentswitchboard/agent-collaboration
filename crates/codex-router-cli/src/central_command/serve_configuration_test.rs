use super::ServeConfiguration;
use crate::central_command::root_lock::lock_root;
use std::os::unix::fs::PermissionsExt;

const CONFIG: &str = r#"{
    // Public link bind, independent of the issuer's audience.
    "listen": "127.0.0.1:0",
    "root": "/tmp/central-fixture",
    "signIn": {
        "issuer": "https://signin.example.invalid",
        "audience": "central-stamp",
        "adminAudience": "central-admin",
        "webLinkAudience": "central-ws-web",
        "cliLinkAudience": "central-ws-cli",
        "allowedWebOrigin": "https://signin.example.invalid",
        "machineAudience": "http://127.0.0.1:49100",
        "publicOrigin": "https://central.example.invalid",
        "jwksUrl": "https://signin.example.invalid/jwks",
        "serviceId": "019f0000-0000-7000-8000-000000000001",
    },
}"#;

#[test]
fn central_serve_reads_only_the_named_jsonc_fields() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("central.jsonc");
    std::fs::write(&path, CONFIG).unwrap();

    let config = ServeConfiguration::read(&path).unwrap();
    assert_eq!(config.listen, "127.0.0.1:0".parse().unwrap());
    assert_eq!(config.root, std::path::Path::new("/tmp/central-fixture"));
    assert_eq!(config.sign_in.machine_audience, "http://127.0.0.1:49100");
    assert_eq!(config.sign_in.web_link_audience, "central-ws-web");
    assert_eq!(config.sign_in.cli_link_audience, "central-ws-cli");
    assert_eq!(
        config.sign_in.allowed_web_origin,
        "https://signin.example.invalid"
    );

    for invalid in [
        CONFIG.replace("\"root\":", "\"root\": \"/tmp/other\", \"root\":"),
        CONFIG.replace(
            "\"root\":",
            "\"publicUrl\": \"https://example.invalid\", \"root\":",
        ),
        CONFIG.replace(
            "\"jwksUrl\":",
            "\"unknownIssuerSetting\": true, \"jwksUrl\":",
        ),
        // The retired single person-link audience is refused by name.
        CONFIG.replace(
            "\"jwksUrl\":",
            "\"personLinkAudience\": \"central-person-link\", \"jwksUrl\":",
        ),
        // The web origin is required; it never falls back to publicOrigin.
        CONFIG.replace(
            "\"allowedWebOrigin\": \"https://signin.example.invalid\",",
            "",
        ),
    ] {
        std::fs::write(&path, invalid).unwrap();
        assert!(ServeConfiguration::read(&path).is_err());
    }
}

#[test]
fn a_serve_root_is_private_and_exclusively_owned() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("central");
    let lock = lock_root(&root).unwrap();

    assert_eq!(
        std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(lock_root(&root).is_err());

    drop(lock);
    std::fs::set_permissions(&root, PermissionsExt::from_mode(0o750)).unwrap();
    assert!(lock_root(&root).is_err());
}

const KEK_DOCUMENT: &str = r#"[{"kek_id":"0195c1e0-0000-7000-8000-000000000001","generation":1,"key_b64url":"VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU","role":"write"}]"#;

/// A configuration that names one key file in its own private folder.
fn configuration_with_key_file(
    directory: &std::path::Path,
    document: &str,
    mode: u32,
) -> std::path::PathBuf {
    let keys = directory.join("keys");
    std::fs::create_dir(&keys).unwrap();
    std::fs::set_permissions(&keys, PermissionsExt::from_mode(0o700)).unwrap();
    let key_file = keys.join("kek.json");
    std::fs::write(&key_file, document).unwrap();
    std::fs::set_permissions(&key_file, PermissionsExt::from_mode(mode)).unwrap();
    let path = directory.join("central.jsonc");
    let text = CONFIG
        .replace(
            "/tmp/central-fixture",
            directory.join("central").to_str().unwrap(),
        )
        .replace(
            "\"signIn\":",
            &format!("\"ticketSigningKekFile\": {key_file:?}, \"signIn\":"),
        );
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn the_ticket_signing_key_file_is_optional_and_read_when_named() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("central.jsonc");
    std::fs::write(&path, CONFIG).unwrap();
    let without = ServeConfiguration::read(&path).unwrap();
    assert!(without.ticket_keys().unwrap().is_none());

    let path = configuration_with_key_file(directory.path(), KEK_DOCUMENT, 0o600);
    let with = ServeConfiguration::read(&path).unwrap();
    assert_eq!(with.ticket_keys().unwrap().unwrap().write_generation(), 1);
}

#[tokio::test]
async fn central_serve_does_not_start_on_a_key_file_it_cannot_trust() {
    use crate::central_command::{
        CentralCommand, CentralCommandError, arguments::ServeArguments, run_central_command,
    };
    use collaboration_central_tokio::KekFileError;

    for (document, mode, expected) in [
        (KEK_DOCUMENT, 0o644, "0600"),
        ("[]", 0o600, "at least one entry"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let config = configuration_with_key_file(directory.path(), document, mode);
        let mut stdout = Vec::new();

        let refusal = run_central_command(
            CentralCommand::Serve(ServeArguments { config }),
            false,
            &mut stdout,
            &mut Vec::new(),
        )
        .await
        .unwrap_err();

        let CentralCommandError::TicketSigningKey(
            error @ (KekFileError::UnsafeFile(_) | KekFileError::InvalidDocument { .. }),
        ) = refusal
        else {
            panic!("expected the key file's refusal, got {refusal:?}");
        };
        assert!(error.to_string().contains(expected), "{error}");
        assert!(!error.to_string().contains("VVVV"), "the key is not shown");
        assert!(stdout.is_empty(), "it never said that it listens");
        assert!(
            !directory.path().join("central").exists(),
            "nothing was opened"
        );
    }
}
