use super::{
    Arc, CliRexDeliveryAdapter, ComposerState, Error, Path, RexDeliveryPort, RexInteractiveHarness,
    RexNudgeKind, VerifiedRexTarget, allowed_directory, geteuid, private_socket, trusted_binary,
};
use crate::domain::{RexBlockId, RexServerUri};
use std::{
    fs,
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::UnixListener,
    },
};
#[test]
fn applications_is_the_only_group_writable_bundle_exception() {
    for (path, mode, uid, bundle, expected) in [
        ("/Applications", 0o775, 0, true, true),
        ("/Applications", 0o777, 0, true, false),
        ("/Applications", 0o775, 501, true, false),
        ("/Applications", 0o775, 0, false, false),
        ("/tmp", 0o777, 0, true, false),
        ("/Applications/other", 0o775, 0, true, false),
        ("/Users/test", 0o755, 501, false, true),
    ] {
        assert_eq!(
            allowed_directory(Path::new(path), mode, uid, bundle),
            expected
        );
    }
}
#[tokio::test]
async fn private_socket_and_absolute_stub_enforce_arguments_and_reject_truncation() {
    let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let dir = root.path();
    let uid = geteuid().as_raw();
    let socket = dir.join("s");
    let _server = UnixListener::bind(
        socket
            .strip_prefix(std::env::current_dir().unwrap())
            .unwrap(),
    )
    .unwrap();
    let binary = dir.join("rex");
    let link = dir.join("linked");
    let chmod =
        |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    chmod(dir, 0o700);
    chmod(&socket, 0o600);
    let script = r#"#!/bin/sh
[ "$1" = "--autostart=false" ] && [ "$2" = "-S" ] && [ "$3" = "unix://$SOCKET" ] || exit 7
case "$4 $5" in
"server status") printf '%s' '{"transport":"unix","admission":"peer_credentials","you":{"uid":OWNER},"instance_id":"019f0000-0000-7000-8000-000000000009"}'; exit ;;
"block inspect") printf '{"block":{"block_id":"%s","creator_name":"com.superlogical.terminal","session_id":"session:test"}}' "$6"; exit ;;
"api call") case "$6" in
  session.view) printf '%s' '{"session_id":"session:test","active_window_id":"active","windows":[{"window_id":"other","focused_block_id":null},{"window_id":"active","focused_block_id":"block:019f0000-0000-7000-8000-000000000001"}]}'; exit ;;
  session.list_clients) printf '%s' '{"clients":[{"info":{"kind":"app"}},{"connection_state":"lost"}]}'; exit ;;
esac ;;
esac
[ "$4" = block ] && [ "$5" = call ] && [ "$6" = "-b" ] || exit 8
case "$8" in
input_mode) printf '%s' '{"echo":false,"signals":false,"canonical":false}' ;;
modes) printf '%s' '{"screen":"alternate","modes":[{"mode":2,"set":false},{"mode":1049,"set":true}]}' ;;
program_status) printf '%s' '{"records":[{"state":"working","owner":{"pid":40}}]}' ;;
process) printf '%s' '{"last_exit":null,"foreground":{"pid":40,"user_id":OWNER,"name":"codex"}}' ;;
format) printf '%s' "$9" > "$0.format"; printf '%s' '{"id":1,"content":"────────\n›\n────────"}' ;;
input) printf '%s' "$9" > "$0.input"; printf '{}' ;;
*) exit 8 ;;
esac
"#;
    let script = script
        .replace("OWNER", &uid.to_string())
        .replace("$SOCKET", &socket.display().to_string());
    fs::write(&binary, script).unwrap();
    chmod(&binary, 0o700);
    symlink(&binary, &link).unwrap();
    assert!(!trusted_binary(Path::new("rex"), uid));
    assert!(!trusted_binary(&link, uid));
    assert!(!trusted_binary(&binary, uid ^ 1));
    assert!(trusted_binary(&binary, uid));
    assert!(private_socket(&socket, uid));
    assert!(!private_socket(&socket, uid ^ 1));
    for mode in [0o720, 0o702, 0o600] {
        chmod(&binary, mode);
        assert!(!trusted_binary(&binary, uid));
    }
    chmod(&binary, 0o700);
    let target = VerifiedRexTarget {
        server: RexServerUri::parse(&format!("unix://{}", socket.display())).unwrap(),
        rex_block_id: RexBlockId::parse("block:019f0000-0000-7000-8000-000000000001").unwrap(),
    };
    let adapter = CliRexDeliveryAdapter::new(
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Some(binary),
        None,
    );
    chmod(&socket, 0o644);
    assert_eq!(
        adapter
            .send_atomic_nudge(&target, RexNudgeKind::Inbox)
            .await,
        Err(Error::InvalidSocketPermissions)
    );
    assert!(!dir.join("rex.input").exists());
    chmod(&socket, 0o600);
    chmod(dir, 0o755);
    assert!(!private_socket(&socket, uid));
    chmod(dir, 0o700);
    assert_eq!(
        adapter
            .probe_composer(&target, RexInteractiveHarness::Codex)
            .await
            .unwrap(),
        ComposerState::Unrecognized
    );
    let params: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("rex.format")).unwrap()).unwrap();
    assert_eq!(
        params,
        serde_json::json!({"format":"text","area":{"from":{"tag":"active","x":0,"y":0}},"trim":true,"max_bytes":65536})
    );
    assert_eq!(adapter.server_status(&target).await.unwrap().1, uid);
    let session = adapter.inspect(&target).await.unwrap();
    assert!(adapter.focused(&target, &session).await.unwrap());
    let clients = adapter.clients(&target, &session).await.unwrap();
    assert_eq!(clients.first().unwrap().kind.as_deref(), Some("app"));
    assert_eq!(
        clients.last().unwrap().connection_state.as_deref(),
        Some("lost")
    );
    let terminal = adapter.terminal_state(&target).await.unwrap();
    assert!(!terminal.keyboard_disabled && !terminal.canonical);
    assert_eq!(terminal.statuses, [(Some(40), "working".to_owned())]);
    assert_eq!(
        adapter.process(&target).await.unwrap().unwrap().user_id,
        uid
    );
    for kind in [
        RexNudgeKind::Inbox,
        RexNudgeKind::Approval,
        RexNudgeKind::Combined,
    ] {
        adapter.send_atomic_nudge(&target, kind).await.unwrap();
        let input: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("rex.input")).unwrap()).unwrap();
        assert_eq!(
            input,
            serde_json::json!({"parts":[{"paste":kind.text()},{"key":"enter"}]})
        );
    }
}
