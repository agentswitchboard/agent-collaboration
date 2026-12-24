//! A session's setup rebuilt from its record (D1 R18; owner Decision 3): as
//! its create built it, with the binding's roots as configured now, and
//! nothing for a record written before the resume inputs were kept.

use super::session_work_roots::ProviderWorkRoots;
use super::{BindingSessionSetup, restore_setup};
use collaboration_protocol::ProviderWorkingDirectory;
use provider_session_machines::harness_lifecycle::SessionWorkRoots;
use std::path::Path;
use switchboard_session_store_contracts::ProviderSessionResumeInputs;

fn folder(path: &Path) -> ProviderWorkingDirectory {
    ProviderWorkingDirectory::try_from(path.display().to_string()).expect("absolute folder")
}

fn configured(root: &Path) -> ProviderWorkRoots {
    ProviderWorkRoots {
        roots: vec![root.join("configured")],
        custom_safe_modes: None,
    }
}

/// Oracle: owner Decision 3, "old rows keep the fallback": a record without a
/// requested mode rebuilds nothing (no folders, no Router auto), so the
/// restored session asks for everything, as before.
#[test]
fn a_record_from_before_the_resume_inputs_rebuilds_nothing() {
    // Arrange
    let root = tempfile::tempdir().expect("root");

    // Act
    let setup = restore_setup(
        &configured(root.path()),
        root.path().to_owned(),
        &ProviderSessionResumeInputs::default(),
    );

    // Assert
    assert_eq!(setup.cwd, root.path());
    assert_eq!(setup.work_roots, SessionWorkRoots::default());
    assert_eq!(setup.scratch_folder, None);
}

#[test]
fn an_auto_record_rebuilds_the_configured_and_named_roots_with_its_scratch_folder() {
    // Arrange
    let root = tempfile::tempdir().expect("root");
    let named = root.path().join("named");
    let scratch = root.path().join("scratch/session-1");
    let resume = ProviderSessionResumeInputs {
        requested_model: None,
        requested_effort: None,
        requested_mode: Some("auto".to_owned()),
        work_roots: Some(vec![folder(&named)]),
        scratch_folder: Some(folder(&scratch)),
    };

    // Act
    let setup = restore_setup(&configured(root.path()), root.path().to_owned(), &resume);

    // Assert
    assert_eq!(setup.cwd, root.path());
    assert_eq!(setup.scratch_folder.as_deref(), Some(scratch.as_path()));
    assert!(setup.work_roots.router_auto);
    assert_eq!(
        setup.work_roots.roots,
        vec![
            root.path().join("configured"),
            root.path().join("tmp"),
            named
        ]
    );
}

#[test]
fn only_auto_includes_project_tmp_without_configured_roots() {
    let cwd = Path::new("/project");
    let configured = ProviderWorkRoots::default();
    let auto = super::session_work_roots(&configured, cwd, &[], true);
    assert_eq!(auto.roots, vec![cwd.join("tmp")]);
    assert!(auto.router_auto);
    assert_eq!(
        super::session_work_roots(&configured, cwd, &[cwd.join("named")], false),
        SessionWorkRoots::default()
    );
}

/// Oracle: D1 R18, "a named mode keeps only its own folders": a record whose
/// create asked for a named mode rebuilds its scratch folder and no work
/// roots, and never Router auto, even if its creator named roots.
#[test]
fn a_named_mode_record_rebuilds_only_its_scratch_folder() {
    // Arrange
    let root = tempfile::tempdir().expect("root");
    let scratch = root.path().join("scratch/session-2");
    let resume = ProviderSessionResumeInputs {
        requested_model: None,
        requested_effort: None,
        requested_mode: Some("default".to_owned()),
        work_roots: Some(vec![folder(&root.path().join("named"))]),
        scratch_folder: Some(folder(&scratch)),
    };

    // Act
    let setup = restore_setup(&configured(root.path()), root.path().to_owned(), &resume);

    // Assert
    assert_eq!(setup.cwd, root.path());
    assert_eq!(setup.scratch_folder.as_deref(), Some(scratch.as_path()));
    assert_eq!(setup.work_roots, SessionWorkRoots::default());
}

/// Oracle: owner Decision 3, "old rows keep the fallback": a restore whose
/// record named no requested mode leaves the mode this Host already holds for
/// the session; one that named it replaces it.
#[test]
fn a_restore_without_a_recorded_mode_keeps_the_mode_already_held() {
    // Arrange
    let setup = BindingSessionSetup::default();
    let created = provider_session_machines::harness_lifecycle::PermissionModeReport {
        requested: Some("auto".to_owned()),
        actual: Some("auto".to_owned()),
        reason: None,
    };
    setup.record_created_mode("session-1", &created);

    // Act
    setup.record_restored_mode(
        "session-1",
        &provider_session_machines::harness_lifecycle::PermissionModeReport::default(),
    );
    let kept = setup.requested_mode("session-1");
    setup.record_restored_mode(
        "session-2",
        &provider_session_machines::harness_lifecycle::PermissionModeReport {
            requested: Some("plan".to_owned()),
            ..provider_session_machines::harness_lifecycle::PermissionModeReport::default()
        },
    );
    let restored = setup.requested_mode("session-2");

    // Assert
    assert_eq!(kept.requested_mode.as_deref(), Some("auto"));
    assert_eq!(restored.requested_mode.as_deref(), Some("plan"));
}

#[test]
fn only_a_removed_custom_mode_is_withheld_on_restore() {
    use provider_session_machines::session_owner::RestoredMode;
    use provider_session_machines::session_setting_machine::{SettingApplication, SettingValueId};
    let safe = ["plan".to_owned()].into_iter().collect();
    let saved = RestoredMode::Reapply {
        application: SettingApplication("019a0000-0000-7000-8000-000000000001".parse().unwrap()),
        value: SettingValueId("trust".into()),
    };
    assert_eq!(super::restore_mode(None, saved.clone(), None), saved);
    for current in [None, Some("ask".to_owned())] {
        assert_eq!(
            super::restore_mode(Some(&safe), saved.clone(), current.clone()),
            RestoredMode::NotInSafeModes {
                current: current.map(SettingValueId)
            }
        );
    }
    for mode in [
        RestoredMode::Observed,
        RestoredMode::NotOffered { current: None },
        RestoredMode::Reapply {
            application: SettingApplication(
                "019a0000-0000-7000-8000-000000000002".parse().unwrap(),
            ),
            value: SettingValueId("plan".into()),
        },
    ] {
        assert_eq!(super::restore_mode(Some(&safe), mode.clone(), None), mode);
    }
}
