use switchboard_local_peer_auth::{PeerPolicy, verify_executable_on_disk};

fn policy() -> PeerPolicy<'static> {
    PeerPolicy {
        identifier: "dev.shravansunder.test.integration",
        team_id: "974QD84WVC",
        allowed_cdhashes: None,
        require_hardened_runtime: true,
        require_empty_entitlements: true,
        allowed_entitlements: &[],
    }
}

#[test]
fn signed_peer_matches_disk_and_pin() {
    use std::os::{
        fd::AsFd,
        unix::net::{UnixListener, UnixStream},
    };
    use switchboard_local_peer_auth::verify_connected_peer;
    let dir = super::broker_sessions::private_root();
    let path = dir.path().join("s");
    let listener = UnixListener::bind(&path).unwrap();
    let _client = UnixStream::connect(&path).unwrap();
    let (peer, _) = listener.accept().unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut expected = policy();
    let hash = verify_executable_on_disk(&exe, &expected).unwrap();
    expected.allowed_cdhashes = Some(std::slice::from_ref(&hash));
    let verified = verify_connected_peer(peer.as_fd(), &expected).unwrap();
    assert_eq!(verified.cdhash, hash);
    assert_eq!(verified.euid, verified.ruid);
    for bad in [
        PeerPolicy {
            allowed_cdhashes: Some(&[[0; 20]]),
            ..expected
        },
        PeerPolicy {
            identifier: "wrong",
            ..expected
        },
        PeerPolicy {
            team_id: "0000000000",
            ..expected
        },
    ] {
        assert!(verify_connected_peer(peer.as_fd(), &bad).is_err());
        assert!(verify_executable_on_disk(&exe, &bad).is_err());
    }
}

#[test]
fn unlisted_entitlement_refused_on_disk_and_live() {
    use std::{
        os::{fd::AsFd, unix::net::UnixListener},
        process::{Command, Stdio},
    };
    use switchboard_local_peer_auth::{PeerAuthError, verify_connected_peer};
    let dir = super::broker_sessions::private_root();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let identities = Command::new("security")
        .args(["find-identity", "-v", "-p", "codesigning"])
        .output()
        .unwrap();
    assert!(identities.status.success());
    let listing = String::from_utf8(identities.stdout).unwrap();
    let identity = listing
        .lines()
        .find(|line| line.contains("Developer ID Application:") && line.contains(policy().team_id))
        .and_then(|line| line.split_whitespace().nth(1))
        .expect("Developer ID for signed fixture");
    let client = dir.path().join("peer");
    let plist = dir.path().join("peer.plist");
    let entitlement = "com.apple.security.get-task-allow";
    std::fs::write(
        &plist,
        format!("<plist version=\"1.0\"><dict><key>{entitlement}</key><true/></dict></plist>"),
    )
    .unwrap();
    std::fs::copy("/usr/bin/nc", &client).unwrap();
    assert!(
        Command::new("codesign")
            .args([
                "--force",
                "--timestamp=none",
                "--sign",
                identity,
                "--identifier",
                policy().identifier,
                "--options",
                "runtime",
                "--entitlements"
            ])
            .arg(&plist)
            .arg(&client)
            .status()
            .unwrap()
            .success()
    );
    let permitted = PeerPolicy {
        require_empty_entitlements: false,
        allowed_entitlements: &[entitlement],
        ..policy()
    };
    let hash = verify_executable_on_disk(&client, &permitted).unwrap();
    let mut child = Command::new(&client)
        .arg("-U")
        .arg(&socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (peer, _) = listener.accept().unwrap();
    let live = verify_connected_peer(peer.as_fd(), &permitted);
    let results = [
        policy(),
        PeerPolicy {
            allowed_entitlements: &["com.apple.security.cs.allow-jit"],
            ..permitted
        },
    ]
    .map(|rule| {
        (
            verify_executable_on_disk(&client, &rule),
            verify_connected_peer(peer.as_fd(), &rule),
        )
    });
    drop(peer);
    child.stdin.take();
    let output = child.wait_with_output().unwrap();
    assert!(output.stdout.is_empty());
    assert_eq!(live.unwrap().cdhash, hash);
    for (disk, connection) in results {
        assert!(matches!(disk, Err(PeerAuthError::Rejected)));
        assert!(matches!(connection, Err(PeerAuthError::Rejected)));
    }
}

#[tokio::test]
async fn mac_authenticator_checks_live_signed_peer_before_assigning_role() {
    use switchboard_router_broker::{
        BrokerRole,
        broker_transport::{LocalPeerAuthenticator, MacOsPeerAuthenticator},
    };
    let dir = super::broker_sessions::private_root();
    let path = dir.path().join("peer");
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let _client = tokio::net::UnixStream::connect(&path).await.unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    let hash = verify_executable_on_disk(&std::env::current_exe().unwrap(), &policy()).unwrap();
    assert_eq!(
        MacOsPeerAuthenticator::signed_test_peer(hash)
            .authenticate(&peer)
            .unwrap(),
        BrokerRole::Gateway
    );
    assert!(
        MacOsPeerAuthenticator::signed_test_peer([0; 20])
            .authenticate(&peer)
            .is_err()
    );
    #[cfg(debug_assertions)]
    assert!(
        MacOsPeerAuthenticator::for_debug()
            .authenticate(&peer)
            .is_err()
    );
}
