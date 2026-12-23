//! Developer ID signed peers with and without a sealed `__TEXT,__info_plist`
//! section, checked on disk and as a live socket peer.
use super::*;
use crate::PeerAuthError;
use std::{
    os::unix::{
        ffi::OsStrExt,
        fs::DirBuilderExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const IDENTIFIER: &str = "dev.shravansunder.test.sealed-bundle-version";
// Connects to argv[1] and waits for the server to close, so the test can
// authenticate a live peer; with no argument it exits at once.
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

struct FixtureDir(PathBuf);
impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn fixture_dir(tag: &str) -> FixtureDir {
    let root = std::env::temp_dir().join(format!("peer-ver-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    std::fs::write(root.join("peer.c"), PEER_SOURCE).unwrap();
    FixtureDir(root)
}

fn developer_id() -> String {
    let listing = Command::new("security")
        .args(["find-identity", "-v", "-p", "codesigning"])
        .output()
        .unwrap();
    assert!(listing.status.success());
    String::from_utf8(listing.stdout)
        .unwrap()
        .lines()
        .find(|line| line.contains("Developer ID Application:") && line.contains("974QD84WVC"))
        .and_then(|line| line.split_whitespace().nth(1))
        .expect("Developer ID for signed fixture unavailable")
        .to_owned()
}

/// Builds and Developer-ID-signs one peer. `version` is the raw plist value
/// element for `CFBundleShortVersionString`; `None` links no Info.plist.
fn signed_peer(dir: &Path, name: &str, version: Option<&str>) -> PathBuf {
    let binary = dir.join(name);
    let mut clang = Command::new("/usr/bin/clang");
    clang.arg(dir.join("peer.c")).arg("-o").arg(&binary);
    if let Some(value) = version {
        let plist = dir.join(format!("{name}.plist"));
        std::fs::write(
            &plist,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{IDENTIFIER}</string><key>CFBundleShortVersionString</key>{value}</dict></plist>
"#
            ),
        )
        .unwrap();
        let mut section = std::ffi::OsString::from("-Wl,-sectcreate,__TEXT,__info_plist,");
        section.push(&plist);
        clang.arg(section);
    }
    assert!(clang.status().unwrap().success(), "clang failed for {name}");
    let signed = Command::new("codesign")
        .args(["--force", "--timestamp=none", "--sign", &developer_id()])
        .args(["--identifier", IDENTIFIER, "--options", "runtime,hard,kill"])
        .arg(&binary)
        .status()
        .unwrap();
    assert!(signed.success(), "codesign failed for {name}");
    binary
}

fn policy(min_version: Option<ReleaseVersion>) -> PeerPolicy<'static> {
    PeerPolicy {
        identifier: IDENTIFIER,
        team_id: "974QD84WVC",
        allowed_cdhashes: None,
        min_version,
        require_hardened_runtime: true,
        require_empty_entitlements: true,
        allowed_entitlements: &[],
    }
}
const fn v(major: u64, minor: u64, patch: u64) -> Option<ReleaseVersion> {
    Some(ReleaseVersion::new(major, minor, patch))
}

fn on_disk(binary: &Path, min: Option<ReleaseVersion>) -> Check<Hash> {
    verify_file(binary.as_os_str().as_bytes(), &policy(min))
}

#[test]
fn sealed_version_meets_floor_on_disk_and_missing_or_malformed_fails_closed() {
    let dir = fixture_dir("disk");
    let versioned = signed_peer(&dir.0, "versioned", Some("<string>0.1.0</string>"));
    let bare = signed_peer(&dir.0, "bare", None);
    let suffixed = signed_peer(&dir.0, "suffixed", Some("<string>0.1.0-alpha</string>"));
    let numeric = signed_peer(&dir.0, "numeric", Some("<integer>1</integer>"));

    let hash = on_disk(&versioned, None).unwrap();
    assert_eq!(on_disk(&versioned, v(0, 1, 0)).unwrap(), hash);
    assert!(on_disk(&versioned, v(0, 0, 9)).is_ok());
    for floor in [v(0, 1, 1), v(0, 2, 0), v(1, 0, 0)] {
        assert!(matches!(on_disk(&versioned, floor), Err(Rejected)));
    }
    // A signature without a sealed version passes only when no floor is set.
    for unversioned in [&bare, &suffixed, &numeric] {
        assert!(on_disk(unversioned, None).is_ok());
        assert!(matches!(on_disk(unversioned, v(0, 0, 0)), Err(Rejected)));
    }
}

#[test]
fn live_peer_version_floor_uses_the_sealed_plist() {
    let dir = fixture_dir("live");
    let versioned = signed_peer(&dir.0, "versioned", Some("<string>0.1.0</string>"));
    let bare = signed_peer(&dir.0, "bare", None);
    let socket = dir.0.join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let check = |binary: &Path, rules: &[(Option<ReleaseVersion>, bool)]| {
        let mut child = Command::new(binary)
            .arg(&socket)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let (peer, _): (UnixStream, _) = listener.accept().unwrap();
        let disk = on_disk(binary, None).unwrap();
        for &(min, accepted) in rules {
            match verify_connected_peer(peer.as_fd(), &policy(min)) {
                Ok(verified) => {
                    assert!(accepted, "{binary:?} accepted below floor {min:?}");
                    assert_eq!(verified.cdhash, disk);
                }
                Err(PeerAuthError::Rejected) => assert!(!accepted, "{binary:?} refused {min:?}"),
                Err(other) => panic!("unexpected {other:?}"),
            }
        }
        drop(peer);
        assert!(child.wait().unwrap().success());
    };
    use std::os::fd::AsFd;
    check(
        &versioned,
        &[
            (None, true),
            (v(0, 1, 0), true),
            (v(0, 1, 1), false),
            (v(1, 0, 0), false),
        ],
    );
    check(&bare, &[(None, true), (v(0, 0, 0), false)]);
}
