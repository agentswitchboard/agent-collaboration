use super::*;
use crate::own_programs::PinnedTestProgram;
use std::{
    io::{Read, Write},
    os::fd::AsFd,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const PEER_SOURCE: &str = r#"#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
int main(int argc, char **argv) {
  if (argc < 2) return 0;
  char ready = 'r';
  if (write(1, &ready, 1) != 1) return 2;
  char cmd;
  while (read(0, &cmd, 1) == 1) {
    if (cmd == 'q') return 0;
    if (cmd != 'c') continue;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return 3;
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    strncpy(addr.sun_path, argv[1], sizeof(addr.sun_path) - 1);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
      close(fd);
      return 4;
    }
    char byte;
    ssize_t n = read(fd, &byte, 1);
    close(fd);
    if (n < 0) return 5;
    char done = 'd';
    if (write(1, &done, 1) != 1) return 6;
  }
  return 0;
}
"#;

const ALT_SOURCE: &str = r#"int main(void) { return 7; }"#;

pub(crate) struct FixtureDir {
    pub(crate) path: PathBuf,
    _directory: tempfile::TempDir,
}
pub(crate) fn fixture_dir(_tag: &str) -> FixtureDir {
    let directory = tempfile::Builder::new()
        .prefix("sock-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in("/tmp")
        .unwrap();
    let root = directory.path().to_owned();
    std::fs::write(root.join("peer.c"), PEER_SOURCE).unwrap();
    std::fs::write(root.join("alt.c"), ALT_SOURCE).unwrap();
    FixtureDir {
        path: root,
        _directory: directory,
    }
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
        .find(|line| {
            line.contains("Developer ID Application:") && line.contains(SWITCHBOARD_TEAM_ID)
        })
        .and_then(|line| line.split_whitespace().nth(1))
        .expect("Developer ID for signed fixture unavailable")
        .to_owned()
}

pub(crate) fn compile_binary(dir: &Path, src: &str, out: &Path) {
    let status = Command::new("/usr/bin/clang")
        .arg(dir.join(src))
        .arg("-o")
        .arg(out)
        .status()
        .unwrap();
    assert!(status.success(), "clang failed for {out:?}");
}

pub(crate) fn sign_developer_id(
    binary: &Path,
    identifier: &str,
    hardened: bool,
    entitlements: Option<&Path>,
) {
    let mut cmd = Command::new("codesign");
    cmd.args(["--force", "--timestamp=none", "--sign", &developer_id()])
        .args(["--identifier", identifier]);
    if hardened {
        cmd.args(["--options", "runtime,hard,kill"]);
    }
    if let Some(ent) = entitlements {
        cmd.arg("--entitlements").arg(ent);
    }
    assert!(cmd.arg(binary).status().unwrap().success());
}

enum PeerCheckOutcome {
    Accepted(VerifiedRunningPeer),
    Rejected(RunningPeerError),
}

impl PeerCheckOutcome {
    fn expect_accepted(self, msg: &str) -> VerifiedRunningPeer {
        match self {
            Self::Accepted(peer) => peer,
            Self::Rejected(err) => panic!("{msg}: {err:?}"),
        }
    }

    fn expect_rejected(self, msg: &str) -> RunningPeerError {
        match self {
            Self::Accepted(peer) => panic!("{msg}: unexpectedly accepted {peer:?}"),
            Self::Rejected(err) => err,
        }
    }
}

pub(crate) struct RunningPeer {
    pub(crate) child: Child,
}

impl RunningPeer {
    pub(crate) fn spawn(binary: &Path, socket: &Path) -> Self {
        let mut child = Command::new(binary)
            .arg(socket)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = [0u8; 1];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut ready)
            .unwrap();
        assert_eq!(ready[0], b'r');
        Self { child }
    }

    fn connect_and_verify(
        &mut self,
        listener: &UnixListener,
        policy: &OwnProgramPolicy,
        allowed: &[OwnProgram],
    ) -> PeerCheckOutcome {
        self.child.stdin.as_mut().unwrap().write_all(b"c").unwrap();
        self.child.stdin.as_mut().unwrap().flush().unwrap();
        let (peer, _): (UnixStream, _) = listener.accept().unwrap();
        let result = policy.verify_running_peer(peer.as_fd(), allowed);
        drop(peer);
        let mut done = [0u8; 1];
        self.child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut done)
            .unwrap();
        assert_eq!(done[0], b'd');
        match result {
            Ok(peer) => PeerCheckOutcome::Accepted(peer),
            Err(err) => PeerCheckOutcome::Rejected(err),
        }
    }

    pub(crate) fn finish(mut self) {
        let _ = self.child.stdin.as_mut().unwrap().write_all(b"q");
        let _ = self.child.stdin.as_mut().unwrap().flush();
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn kernel_peer_check_accepts_running_signed_program_after_remove_or_replace() {
    let dir = fixture_dir("replace");
    let socket = dir.path.join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let policy = OwnProgramPolicy::release();

    #[derive(Clone, Copy)]
    enum Mutation {
        Removed,
        ReplacedSigned,
        ReplacedUnsigned,
    }

    for (idx, mutation) in [
        Mutation::Removed,
        Mutation::ReplacedSigned,
        Mutation::ReplacedUnsigned,
    ]
    .into_iter()
    .enumerate()
    {
        for connect_before in [true, false] {
            let case_dir = dir.path.join(format!("c{idx}-{connect_before}"));
            std::fs::create_dir_all(&case_dir).unwrap();
            let bin = case_dir.join("router");
            compile_binary(&dir.path, "peer.c", &bin);
            sign_developer_id(&bin, OwnProgram::Router.release_identifier(), true, None);
            let disk_hash =
                crate::verify_executable_on_disk(&bin, &OwnProgram::Router.release_policy(None))
                    .unwrap();

            let mut proc = RunningPeer::spawn(&bin, &socket);
            if connect_before {
                let first = proc
                    .connect_and_verify(&listener, &policy, &OwnProgram::ALL)
                    .expect_accepted("initial connection must pass");
                assert_eq!(first.program, Some(OwnProgram::Router));
                assert_eq!(first.cdhash, Some(disk_hash));
                assert!(!first.used_file_fallback);
            }

            match mutation {
                Mutation::Removed => std::fs::remove_file(&bin).unwrap(),
                Mutation::ReplacedSigned => {
                    let repl = case_dir.join("repl-signed");
                    compile_binary(&dir.path, "alt.c", &repl);
                    sign_developer_id(&repl, OwnProgram::Router.release_identifier(), true, None);
                    std::fs::rename(&repl, &bin).unwrap();
                }
                Mutation::ReplacedUnsigned => {
                    // Replace the running binary's path with an unexecuted plain file
                    // (never executed) to confirm kernel verification ignores disk state.
                    let repl = case_dir.join("repl-script");
                    std::fs::write(&repl, b"#!/bin/sh\nexit 0\n").unwrap();
                    std::fs::rename(&repl, &bin).unwrap();
                }
            }

            let after = proc
                .connect_and_verify(&listener, &policy, &OwnProgram::ALL)
                .expect_accepted("connection after file mutation must still pass via kernel state");
            assert_eq!(after.program, Some(OwnProgram::Router));
            assert_eq!(after.cdhash, Some(disk_hash));
            assert!(!after.used_file_fallback);
            proc.finish();
        }
    }
}

#[test]
fn kernel_peer_check_rejects_system_wrong_identifier_unhardened_and_entitled_peers() {
    let dir = fixture_dir("reject");
    let socket = dir.path.join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let policy = OwnProgramPolicy::release();

    // 1. Apple system binary (/usr/bin/nc) connecting to the Unix socket: refused
    // (validation category is platform, not Developer ID, and team is absent).
    let mut nc = Command::new("/usr/bin/nc")
        .args(["-U", socket.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let (peer, _): (UnixStream, _) = listener.accept().unwrap();
    let err = policy
        .verify_running_peer(peer.as_fd(), &OwnProgram::ALL)
        .expect_err("system binary must be refused");
    assert_eq!(
        err.reason,
        RunningPeerRejectionReason::ValidationCategoryRejected
    );
    drop(peer);
    let _ = nc.kill();
    let _ = nc.wait();

    // 2. Signed with one of our identifiers, but not in the allowed set.
    let cli = dir.path.join("cli");
    compile_binary(&dir.path, "peer.c", &cli);
    sign_developer_id(
        &cli,
        OwnProgram::Collaboration.release_identifier(),
        true,
        None,
    );
    let mut proc = RunningPeer::spawn(&cli, &socket);
    let err = proc
        .connect_and_verify(&listener, &policy, &OwnProgram::APP_PROGRAMS)
        .expect_rejected("CLI program must be refused on app-only check");
    assert_eq!(err.reason, RunningPeerRejectionReason::IdentityNotAllowed);
    proc.finish();

    // 3. Developer ID signed under a test identifier is refused by release policy.
    let other_id = dir.path.join("other-id");
    compile_binary(&dir.path, "peer.c", &other_id);
    sign_developer_id(&other_id, "dev.shravansunder.test.other-peer", true, None);
    let mut proc = RunningPeer::spawn(&other_id, &socket);
    let err = proc
        .connect_and_verify(&listener, &policy, &OwnProgram::ALL)
        .expect_rejected("test identifier must be refused by release policy");
    assert_eq!(err.reason, RunningPeerRejectionReason::IdentityNotAllowed);
    proc.finish();

    // 4. Developer ID signed without hardened runtime.
    let unhardened = dir.path.join("unhardened");
    compile_binary(&dir.path, "peer.c", &unhardened);
    sign_developer_id(
        &unhardened,
        OwnProgram::Router.release_identifier(),
        false,
        None,
    );
    let mut proc = RunningPeer::spawn(&unhardened, &socket);
    let err = proc
        .connect_and_verify(&listener, &policy, &OwnProgram::ALL)
        .expect_rejected("unhardened binary must be refused");
    assert_eq!(err.reason, RunningPeerRejectionReason::KernelStatusRejected);
    proc.finish();

    // 5. Developer ID signed with empty {} entitlements is accepted.
    let empty_plist = dir.path.join("empty.plist");
    std::fs::write(
        &empty_plist,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict/></plist>
"#,
    )
    .unwrap();
    let empty_ent = dir.path.join("empty-ent");
    compile_binary(&dir.path, "peer.c", &empty_ent);
    sign_developer_id(
        &empty_ent,
        OwnProgram::Gateway.release_identifier(),
        true,
        Some(&empty_plist),
    );
    let mut proc = RunningPeer::spawn(&empty_ent, &socket);
    let ok = proc
        .connect_and_verify(&listener, &policy, &OwnProgram::APP_PROGRAMS)
        .expect_accepted("empty {} entitlements must be accepted");
    assert_eq!(ok.program, Some(OwnProgram::Gateway));
    proc.finish();

    // 6. Developer ID signed with a non-empty entitlement is refused.
    let jit_plist = dir.path.join("jit.plist");
    std::fs::write(
        &jit_plist,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.cs.allow-jit</key><true/></dict></plist>
"#,
    )
    .unwrap();
    let entitled = dir.path.join("entitled");
    compile_binary(&dir.path, "peer.c", &entitled);
    sign_developer_id(
        &entitled,
        OwnProgram::Gateway.release_identifier(),
        true,
        Some(&jit_plist),
    );
    let mut proc = RunningPeer::spawn(&entitled, &socket);
    let err = proc
        .connect_and_verify(&listener, &policy, &OwnProgram::APP_PROGRAMS)
        .expect_rejected("entitled binary must be refused");
    assert_eq!(err.reason, RunningPeerRejectionReason::EntitlementsNotEmpty);
    proc.finish();
}

#[test]
fn current_signed_test_process_authenticates_under_pinned_test_policy() {
    let pin = PinnedTestProgram::current_process(OwnProgram::Router)
        .expect("signed test binary must inspect its own identity and cdhash");
    let policy = OwnProgramPolicy::pinned_test(vec![pin.clone()]);
    let (client, server) = UnixStream::pair().unwrap();
    let verified = policy
        .verify_running_peer(server.as_fd(), &[OwnProgram::Router])
        .expect("pinned current test process must pass");
    assert_eq!(verified.program, Some(OwnProgram::Router));
    assert_eq!(verified.cdhash, Some(pin.cdhash));
    drop(client);
}
