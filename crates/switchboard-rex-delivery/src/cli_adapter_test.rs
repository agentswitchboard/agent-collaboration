use super::{
    Arc, CliRexDeliveryAdapter, ComposerState, Error, Path, RexDeliveryPort,
    RexInteractiveHarness as Harness, RexKeys, RexServerUri, VerifiedRexTarget, allowed_directory,
    geteuid, private_socket, trusted_binary,
};
use crate::domain::{RexBlockId, RexNudgeKind};
use serde_json::{Value, json};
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
        ("/tmp/work", 0o755, 501, false, true),
    ] {
        assert_eq!(
            allowed_directory(Path::new(path), mode, uid, bundle),
            expected
        );
    }
}

/// Stands where the Rex program would, and answers with what the real one answered
/// (tests/replies). Each call is written down with its payload.
struct RecordedRex {
    root: tempfile::TempDir,
    _socket: UnixListener,
    target: VerifiedRexTarget,
    adapter: CliRexDeliveryAdapter,
}
const SCRIPT: &str = r#"#!/bin/sh
[ "$1" = "--autostart=false" ] && [ "$2" = "-S" ] && [ "$3" = "unix://SOCKET" ] || exit 7
cd "$(dirname "$0")" || exit 7
answer() {
  printf '%s\n' "$2" >> "$1.calls"
  [ -f "$1.next" ] && mv "$1.next" "$1.json"
  if [ -f "$1.stderr" ]; then cat "$1.stderr" >&2; exit "$(cat "$1.exit")"; fi
  cat "$1.json"
}
case "$4 $5 $6" in
"server status --json") answer server_status ;;
"block inspect block:019f0000-0000-7000-8000-000000000001") answer block_inspect ;;
"block call -b") [ "$7" = "block:019f0000-0000-7000-8000-000000000001" ] && answer "$8" "$9" ;;
"api call session.view") answer session_view "$7" ;;
"api call session.list_clients") answer session_list_clients "$7" ;;
*) exit 8 ;;
esac
"#;
const BLOCK: &str = "block:019f0000-0000-7000-8000-000000000001";
fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}
impl RecordedRex {
    fn new() -> Self {
        let here = std::env::current_dir().unwrap();
        let root = tempfile::tempdir_in(&here).unwrap();
        let dir = root.path();
        chmod(dir, 0o700);
        let socket = dir.join("s");
        let listener = UnixListener::bind(socket.strip_prefix(&here).unwrap()).unwrap();
        chmod(&socket, 0o600);
        let binary = dir.join("rex");
        fs::write(
            &binary,
            SCRIPT.replace("SOCKET", &socket.display().to_string()),
        )
        .unwrap();
        chmod(&binary, 0o700);
        let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/replies");
        for reply in fs::read_dir(recorded).unwrap() {
            let reply = reply.unwrap().path();
            if reply.extension().is_some_and(|kind| kind == "json") {
                fs::copy(&reply, dir.join(reply.file_name().unwrap())).unwrap();
            }
        }
        let rex = Self {
            target: VerifiedRexTarget {
                server: RexServerUri::parse(&format!("unix://{}", socket.display())).unwrap(),
                rex_block_id: RexBlockId::parse(BLOCK).unwrap(),
            },
            adapter: CliRexDeliveryAdapter::new(
                Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
                Some(binary),
                None,
            ),
            _socket: listener,
            root,
        };
        // Only what names the recording's own server, pane and person is replaced.
        rex.change("server_status", |reply| {
            *reply.pointer_mut("/listeners/0/endpoint").unwrap() =
                json!(format!("unix://{}", socket.display()));
            *reply.pointer_mut("/you/uid").unwrap() = json!(geteuid().as_raw());
        });
        rex.change("block_inspect", |reply| {
            *reply.pointer_mut("/block/block_id").unwrap() = json!(BLOCK);
        });
        rex
    }
    fn change(&self, reply: &str, change: impl FnOnce(&mut Value)) {
        let path = self.root.path().join(format!("{reply}.json"));
        let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut value);
        fs::write(path, value.to_string()).unwrap();
    }
    fn screen(&self, reply: &str, harness: &str, state: &str) {
        let screens = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/screens");
        fs::copy(
            screens.join(harness).join(format!("{state}.json")),
            self.root.path().join(reply),
        )
        .unwrap();
    }
    fn fail(&self, reply: &str, exit: i32, message: &str) {
        fs::write(self.root.path().join(format!("{reply}.stderr")), message).unwrap();
        fs::write(
            self.root.path().join(format!("{reply}.exit")),
            exit.to_string(),
        )
        .unwrap();
    }
    fn calls(&self, method: &str) -> Vec<Value> {
        fs::read_to_string(self.root.path().join(format!("{method}.calls")))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

#[tokio::test]
async fn only_a_private_socket_and_an_absolute_trusted_program_are_used() {
    let rex = RecordedRex::new();
    let dir = rex.root.path();
    let uid = geteuid().as_raw();
    let (binary, socket, link) = (dir.join("rex"), dir.join("s"), dir.join("linked"));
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
    chmod(&socket, 0o644);
    assert_eq!(
        rex.adapter
            .type_keys(&rex.target, RexKeys::LineAndEnter(RexNudgeKind::Inbox))
            .await,
        Err(Error::InvalidSocketPermissions)
    );
    assert!(rex.calls("input").is_empty());
    chmod(&socket, 0o600);
    chmod(dir, 0o755);
    assert!(!private_socket(&socket, uid));
    chmod(dir, 0o700);
}

#[tokio::test]
async fn every_recorded_reply_of_the_real_rex_is_understood() {
    let rex = RecordedRex::new();
    let (adapter, target) = (&rex.adapter, &rex.target);
    let uid = geteuid().as_raw();
    let (instance, caller) = adapter.server_status(target).await.unwrap();
    assert_eq!(caller, uid);
    assert_eq!(
        instance.0.to_string(),
        "019f0000-0000-7000-8000-000000000107"
    );
    let session = adapter.inspect(target).await.unwrap();
    assert!(session.0.starts_with("session:"));
    assert!(!adapter.focused(target, &session).await.unwrap());
    rex.change("session_view", |view| {
        *view.pointer_mut("/windows/0/focused_block_id").unwrap() = json!(BLOCK);
    });
    assert!(adapter.focused(target, &session).await.unwrap());
    let clients = adapter.clients(target, &session).await.unwrap();
    let client = clients.first().unwrap();
    assert_eq!(client.kind.as_deref(), Some("cli"));
    assert_eq!(client.connection_state.as_deref(), Some("connected"));
    let terminal = adapter.terminal_state(target).await.unwrap();
    assert!(!terminal.keyboard_disabled && !terminal.canonical && !terminal.echo);
    assert_eq!(terminal.statuses, [(Some(4242), "idle".to_owned())]);
    let running = adapter.process(target).await.unwrap().unwrap();
    assert_eq!((running.pid, running.name.as_str()), (4242, "2.1.358"));
    assert!(Harness::Claude.accepts(&running));
    assert!(!Harness::Cursor.accepts(&running));
}

#[tokio::test]
async fn a_missing_or_odd_field_is_named_and_an_old_rex_is_refused_as_such() {
    for (reply, pointer, field) in [
        ("server_status", "/api_revision", "api_revision"),
        ("server_status", "/instance_id", "instance_id"),
        ("server_status", "/you/transport", "transport"),
        ("server_status", "/listeners/0/admission", "admission"),
        ("block_inspect", "/session_id", "session_id"),
        ("block_inspect", "/block/creator_name", "creator_name"),
        ("process", "/foreground", "foreground"),
        ("process", "/foreground/user_id", "user_id"),
        ("input_mode", "/canonical", "canonical"),
        ("modes", "/modes/0/set", "set"),
        ("program_status", "/records/0/state", "state"),
    ] {
        for odd in [Value::Null, json!([])] {
            let rex = RecordedRex::new();
            rex.change(reply, |value| *value.pointer_mut(pointer).unwrap() = odd);
            let (adapter, target) = (&rex.adapter, &rex.target);
            let error = match reply {
                "server_status" => adapter.server_status(target).await.err(),
                "block_inspect" => adapter.inspect(target).await.err(),
                "process" => adapter.process(target).await.err(),
                _ => adapter.terminal_state(target).await.err(),
            };
            let expected = if field == "foreground" {
                ["pid", "foreground"]
            } else {
                [field, field]
            };
            assert!(
                expected
                    .map(|field| Some(Error::ProtocolError(field)))
                    .contains(&error),
                "{reply}{pointer}: {error:?}"
            );
        }
    }
    let rex = RecordedRex::new();
    rex.change("server_status", |status| status["api_revision"] = json!(31));
    assert_eq!(
        rex.adapter.server_status(&rex.target).await,
        Err(Error::RexTooOld)
    );
    // The address we called must be one the server itself names, admitted by the socket's peer.
    for (pointer, value, error) in [
        (
            "/listeners/0/endpoint",
            json!("unix:///other.sock"),
            Error::ProtocolError("listeners"),
        ),
        (
            "/listeners/0/admission",
            json!("anonymous"),
            Error::InvalidPeer,
        ),
        ("/you/uid", json!(1), Error::InvalidPeer),
    ] {
        let rex = RecordedRex::new();
        rex.change("server_status", |s| {
            *s.pointer_mut(pointer).unwrap() = value
        });
        assert_eq!(rex.adapter.server_status(&rex.target).await, Err(error));
    }
}

#[tokio::test]
async fn a_closed_pane_and_an_absent_server_are_told_apart() {
    let recorded = include_str!("../tests/replies/block_inspect.missing.stderr");
    for (exit, message, error) in [
        (3, recorded, Error::BlockClosed),
        (
            1,
            "Error: rex server is not running",
            Error::ServerUnreachable,
        ),
        (
            1,
            "Error: block a81ddc has no method \"process\"",
            Error::ProtocolError("error reply"),
        ),
    ] {
        let rex = RecordedRex::new();
        rex.fail("process", exit, message);
        assert_eq!(rex.adapter.process(&rex.target).await.err(), Some(error));
    }
}

#[tokio::test]
async fn the_input_line_is_read_from_the_styled_live_screen() {
    let rex = RecordedRex::new();
    rex.screen("format.json", "claude", "suggestion");
    let read = || rex.adapter.probe_composer(&rex.target, Harness::Claude);
    assert_eq!(read().await, Ok(ComposerState::Empty));
    assert_eq!(
        rex.calls("format"),
        [json!({
            "format":"vt","area":{"from":{"tag":"active","x":0,"y":0}},"trim":true,
            "extra_cursor":true,"max_bytes":983_040
        })]
    );
    // A reply with an id is only the first part of the screen.
    rex.change("format", |reply| reply["id"] = json!(1));
    assert_eq!(read().await, Ok(ComposerState::Unrecognized));
    rex.change("format", |reply| *reply = json!({"content":"","eof":true}));
    assert_eq!(read().await, Ok(ComposerState::Unrecognized));
    rex.change("format", |reply| *reply = json!({"eof":true}));
    assert_eq!(read().await, Err(Error::ProtocolError("content")));
}

#[tokio::test]
async fn everything_that_is_typed_goes_in_one_write() {
    let kind = RexNudgeKind::Combined;
    let (paste, enter) = (json!({"paste":kind.text()}), json!({"key":"enter"}));
    for (keys, parts) in [
        (RexKeys::LineAndEnter(kind), json!([paste, enter])),
        (RexKeys::Line(kind), json!([paste])),
        (RexKeys::Enter, json!([enter])),
    ] {
        let rex = RecordedRex::new();
        assert_eq!(rex.adapter.type_keys(&rex.target, keys).await, Ok(()));
        assert_eq!(rex.calls("input"), [json!({"parts": parts})]);
    }
}
