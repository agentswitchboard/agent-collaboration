use crate::macos_running_peer::tests::{
    RunningPeer, compile_binary, fixture_dir, sign_developer_id,
};
use crate::{
    CallerUnknown, ProgramRun, SWITCHBOARD_TEAM_ID, SignatureCategory, process_run,
    process_signature, run_is_alive,
};

#[test]
fn running_signature_survives_unlink_and_reports_enabled_rights() {
    let dir = fixture_dir("signature");
    let id = "dev.shravansunder.test.process-signature";
    for (name, keys) in [
        ("jit", vec!["com.apple.security.cs.allow-jit"]),
        (
            "debug",
            vec![
                "com.apple.security.cs.allow-dyld-environment-variables",
                "com.apple.security.get-task-allow",
            ],
        ),
    ] {
        let bin = dir.path.join(name);
        let plist = dir.path.join("rights.plist");
        let rights: String = keys
            .iter()
            .rev()
            .map(|key| format!("<key>{key}</key><true/>"))
            .collect();
        std::fs::write(
            &plist,
            format!(r#"<?xml version="1.0"?><plist version="1.0"><dict>{rights}</dict></plist>"#),
        )
        .unwrap();
        compile_binary(&dir.path, "peer.c", &bin);
        sign_developer_id(&bin, id, true, Some(&plist));
        let peer = RunningPeer::spawn(&bin, &dir.path.join("s"));
        let pid = i32::try_from(peer.child.id()).unwrap();
        let run = process_run(pid).unwrap().unwrap();
        let before = process_signature(run).unwrap();
        assert_eq!(before.category, SignatureCategory::DeveloperId);
        assert_eq!(before.team_id.as_deref(), Some(SWITCHBOARD_TEAM_ID));
        assert_eq!(before.identifier.as_deref(), Some(id));
        assert!(before.cdhash.is_some());
        assert_eq!(before.entitlement_keys, keys);
        assert_eq!(before.status_flags & 4 != 0, name == "debug");
        std::fs::remove_file(&bin).unwrap();
        assert_eq!(process_signature(run).unwrap(), before);
        peer.finish();
    }
}

#[test]
fn platform_signature_and_process_incarnation_are_independent_of_filename() {
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let pid = i32::try_from(child.id()).unwrap();
    let run = process_run(pid).unwrap().unwrap();
    let stale = ProgramRun::new(pid, run.started_seconds(), run.started_microseconds() ^ 1);
    let signature = process_signature(run);
    let live = run_is_alive(run);
    let reused = run_is_alive(stale);
    let wrong = process_signature(stale);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(live, Ok(true));
    assert_eq!(reused, Ok(false));
    assert_eq!(wrong, Err(CallerUnknown::Ended));
    assert_eq!(process_run(pid), Ok(None));
    assert_eq!(run_is_alive(run), Ok(false));
    let signature = signature.unwrap();
    assert_eq!(signature.category, SignatureCategory::Platform);
    assert_eq!(signature.team_id, None);
    assert_eq!(signature.identifier.as_deref(), Some("com.apple.sleep"));
    assert!(signature.entitlement_keys.is_empty());
}

#[test]
fn entitlement_dictionary_ignores_disabled_rights_and_rejects_bad_plists() {
    assert_eq!(super::enabled_keys(br#"<plist version="1.0"><dict><key>disabled</key><false/><key>group</key><array/></dict></plist>"#), Some(vec!["group".to_owned()]));
    assert_eq!(super::enabled_keys(b"broken"), None);
}
