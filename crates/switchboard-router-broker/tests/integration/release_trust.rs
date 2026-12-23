//! The release broker trusts a live peer by its Developer ID signature, exact
//! identifier and its own sealed `Info.plist` version floor, without CDHash pins.
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use switchboard_router_broker::{
    BrokerRole,
    broker_transport::{
        LocalPeerAuthenticator, MIN_DAEMON_VERSION, MIN_GATEWAY_VERSION, MacOsPeerAuthenticator,
        ReleaseVersion, TEAM,
    },
};

const GATEWAY: &str = "dev.shravansunder.agentstudio-gateway";
const DAEMON: &str = "dev.shravansunder.agentstudio-daemon";
// Connects to argv[1] and waits for the broker side to close.
const PEER_SOURCE: &str = r#"#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
int main(int argc, char **argv) {
  if (argc < 2) return 0;
  int fd = socket(AF_UNIX, SOCK_STREAM, 0);
  struct sockaddr_un addr;
  memset(&addr, 0, sizeof(addr));
  addr.sun_family = AF_UNIX;
  strncpy(addr.sun_path, argv[1], sizeof(addr.sun_path) - 1);
  if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) return 1;
  char byte;
  return read(fd, &byte, 1) < 0;
}
"#;

enum Signing {
    DeveloperId,
    LinkerOnly,
}

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn developer_id() -> TestResult<String> {
    let listing = Command::new("security")
        .args(["find-identity", "-v", "-p", "codesigning"])
        .output()?;
    if !listing.status.success() {
        return Err("failed to list fixture signing identities".into());
    }
    let identity = String::from_utf8(listing.stdout)?
        .lines()
        .find(|line| line.contains("Developer ID Application:") && line.contains(TEAM))
        .and_then(|line| line.split_whitespace().nth(1))
        .map(str::to_owned)
        .ok_or("Developer ID for signed fixture unavailable")?;
    Ok(identity)
}

fn text(version: ReleaseVersion) -> String {
    format!("{}.{}.{}", version.major, version.minor, version.patch)
}

fn just_below(floor: ReleaseVersion) -> ReleaseVersion {
    let below = match (floor.major, floor.minor, floor.patch) {
        (major, minor, patch @ 1..) => ReleaseVersion::new(major, minor, patch - 1),
        (major, minor @ 1.., 0) => ReleaseVersion::new(major, minor - 1, 999),
        (major, 0, 0) => ReleaseVersion::new(major - 1, 999, 999),
    };
    assert!(below < floor);
    below
}

/// Builds one peer whose signature seals `version` (or no Info.plist).
fn peer(
    dir: &Path,
    name: &str,
    identifier: &str,
    version: Option<&str>,
    signing: Signing,
) -> TestResult<PathBuf> {
    let source = dir.join("peer.c");
    std::fs::write(&source, PEER_SOURCE)?;
    let binary = dir.join(name);
    let mut clang = Command::new("/usr/bin/clang");
    clang.arg(&source).arg("-o").arg(&binary);
    if let Some(version) = version {
        let plist = dir.join(format!("{name}.plist"));
        std::fs::write(
            &plist,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{identifier}</string><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>
"#
            ),
        )?;
        let mut section = std::ffi::OsString::from("-Wl,-sectcreate,__TEXT,__info_plist,");
        section.push(&plist);
        clang.arg(section);
    }
    if !clang.status()?.success() {
        return Err(format!("clang failed for {name}").into());
    }
    if let Signing::DeveloperId = signing {
        let signed = Command::new("codesign")
            .args(["--force", "--timestamp=none", "--sign", &developer_id()?])
            .args(["--identifier", identifier, "--options", "runtime,hard,kill"])
            .arg(&binary)
            .status()?;
        if !signed.success() {
            return Err(format!("codesign failed for {name}").into());
        }
    }
    Ok(binary)
}

/// Runs `binary` as a live peer and returns the release authenticator's verdict.
async fn authenticate_release(dir: &Path, binary: &Path) -> TestResult<io::Result<BrokerRole>> {
    let socket = dir.join("s");
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let mut child = Command::new(binary)
        .arg(&socket)
        .stdin(Stdio::null())
        .spawn()?;
    let (stream, _) = listener.accept().await?;
    let role = MacOsPeerAuthenticator::for_release().authenticate(&stream);
    drop(stream);
    if !child.wait()?.success() {
        return Err(format!("peer {binary:?} exited unsuccessfully").into());
    }
    Ok(role)
}

#[tokio::test]
async fn release_accepts_each_peer_at_its_own_floor_without_a_manifest() {
    let root = super::broker_sessions::private_root();
    let dir = root.path();
    let gateway = peer(
        dir,
        "gateway",
        GATEWAY,
        Some(&text(MIN_GATEWAY_VERSION)),
        Signing::DeveloperId,
    )
    .unwrap();
    let daemon = peer(
        dir,
        "daemon",
        DAEMON,
        Some(&text(MIN_DAEMON_VERSION)),
        Signing::DeveloperId,
    )
    .unwrap();
    assert_eq!(
        authenticate_release(dir, &gateway).await.unwrap().unwrap(),
        BrokerRole::Gateway
    );
    assert_eq!(
        authenticate_release(dir, &daemon).await.unwrap().unwrap(),
        BrokerRole::Daemon
    );
}

#[tokio::test]
async fn release_refuses_old_unversioned_unsigned_or_misidentified_peers() {
    let root = super::broker_sessions::private_root();
    let dir = root.path();
    let floor = text(MIN_GATEWAY_VERSION);
    let refused = [
        peer(
            dir,
            "old-gateway",
            GATEWAY,
            Some(&text(just_below(MIN_GATEWAY_VERSION))),
            Signing::DeveloperId,
        )
        .unwrap(),
        peer(
            dir,
            "old-daemon",
            DAEMON,
            Some(&text(just_below(MIN_DAEMON_VERSION))),
            Signing::DeveloperId,
        )
        .unwrap(),
        peer(dir, "unversioned", GATEWAY, None, Signing::DeveloperId).unwrap(),
        peer(dir, "unsigned", GATEWAY, Some(&floor), Signing::LinkerOnly).unwrap(),
        peer(
            dir,
            "debug-identity",
            &format!("{GATEWAY}.debug"),
            Some(&floor),
            Signing::DeveloperId,
        )
        .unwrap(),
        peer(
            dir,
            "test-identity",
            "dev.shravansunder.test.integration",
            Some(&floor),
            Signing::DeveloperId,
        )
        .unwrap(),
    ];
    for binary in refused {
        let verdict = authenticate_release(dir, &binary).await.unwrap();
        assert!(
            matches!(&verdict, Err(e) if e.kind() == io::ErrorKind::PermissionDenied),
            "{binary:?} was not refused: {verdict:?}"
        );
    }
}
