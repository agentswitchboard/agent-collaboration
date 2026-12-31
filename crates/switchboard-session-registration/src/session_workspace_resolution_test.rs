use super::*;
use central_engine_test_support::reach::ReachTracker;
use hegel::generators as gs;
use switchboard_message_system::workspace_default_store::CanonicalFolder;
use workspace_ids::WorkspaceId;

fn workspace(n: u8) -> WorkspaceId {
    format!("019ac19f-aa00-7000-8000-{n:012x}").parse().unwrap()
}

#[test]
fn hegel_d136_resolution_walks_actual_ancestors_before_the_mac_default() {
    let mut reach = ReachTracker::new(&[
        "none",
        "single",
        "retired",
        "folder",
        "mac",
        "ambiguous",
        "stale",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let count = case.draw(gs::integers::<u8>().max_value(5));
        let depth = case.draw(gs::integers::<u8>().min_value(1).max_value(10));
        let legacy = case.draw(gs::booleans());
        let choices: Vec<_> = (0..count)
            .map(|n| MachineWorkspace {
                workspace_id: workspace(n),
                name: format!("name-{n}").try_into().unwrap(),
            })
            .collect();
        let mut defaults = WorkspaceDefaults::default();
        let mut cwd = PathBuf::from("/");
        let mut nearest = None;
        for level in 0..depth {
            let segment = format!("folder-{level}");
            let sibling = cwd.join(format!("{segment}-elsewhere"));
            defaults.folders.push((
                CanonicalFolder::try_from(sibling.display().to_string()).unwrap(),
                workspace(99),
            ));
            cwd.push(segment);
            if case.draw(gs::integers::<u8>().max_value(4)) == 0 {
                let id = workspace(case.draw(gs::integers::<u8>().max_value(6)));
                defaults.folders.push((
                    CanonicalFolder::try_from(cwd.display().to_string()).unwrap(),
                    id.clone(),
                ));
                nearest = Some((id, WorkspaceSource::FolderDefault));
            }
        }
        if case.draw(gs::booleans()) {
            defaults.folders.reverse();
        }
        if case.draw(gs::booleans()) {
            defaults.mac = Some(workspace(case.draw(gs::integers::<u8>().max_value(6))));
        }
        let allowed_count = usize::from(count);
        let expected = match count {
            0 => Err(WorkspaceSelectionError::NoAllowedWorkspace),
            1 => Ok(ResolvedWorkspace {
                workspace_id: workspace(0),
                workspace_source: WorkspaceSource::SingleAllowed,
            }),
            _ if legacy => Err(WorkspaceSelectionError::LegacySettingsSection),
            _ => match nearest.or_else(|| {
                defaults
                    .mac
                    .clone()
                    .map(|id| (id, WorkspaceSource::MacDefault))
            }) {
                None => Err(WorkspaceSelectionError::Ambiguous {
                    allowed_count,
                    hint: crate::WorkspaceHint::Show,
                }),
                Some((workspace_id, workspace_source))
                    if (0..count).any(|n| workspace(n) == workspace_id) =>
                {
                    Ok(ResolvedWorkspace {
                        workspace_id,
                        workspace_source,
                    })
                }
                Some(_) => Err(WorkspaceSelectionError::DefaultNotAllowed {
                    allowed_count,
                    hint: crate::WorkspaceHint::Show,
                }),
            },
        };
        assert_eq!(
            select_workspace(&choices, &defaults, legacy, &cwd),
            expected
        );
        reach.mark(match expected {
            Err(WorkspaceSelectionError::NoAllowedWorkspace) => "none",
            Err(WorkspaceSelectionError::LegacySettingsSection) => "retired",
            Err(WorkspaceSelectionError::Ambiguous { .. }) => "ambiguous",
            Err(WorkspaceSelectionError::DefaultNotAllowed { .. }) => "stale",
            Ok(choice) => match choice.workspace_source {
                WorkspaceSource::SingleAllowed => "single",
                WorkspaceSource::FolderDefault => "folder",
                WorkspaceSource::MacDefault => "mac",
                _ => panic!("unexpected source"),
            },
            _ => panic!("unexpected error"),
        });
    })
    .settings(hegel::Settings::new().test_cases(1024))
    .run();
    reach.assert_all_reached();
    println!("{reach:?}");
}

#[tokio::test]
async fn damaged_folder_default_never_falls_back_to_the_mac_workspace() {
    use central_link_protocol::{
        CentralCall, CentralCallReply, machine_workspaces_rpc::MachineWorkspacesReply,
    };
    use router_clock::ClockNow as _;
    use sqlx::Connection;
    use switchboard_message_system::workspace_default_store::WorkspaceDefaultScope;
    let fixture = crate::registration_fixture::RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().canonicalize().unwrap().display().to_string();
    let preferences = WorkspacePreferences::new(root.path(), false);
    let mut store = preferences.store().await.unwrap().lock().await;
    for (scope, id) in [
        (WorkspaceDefaultScope::Mac, workspace(1)),
        (
            WorkspaceDefaultScope::Folder(CanonicalFolder::try_from(cwd.clone()).unwrap()),
            workspace(2),
        ),
    ] {
        store
            .set(&scope, &id, fixture.clock.utc_now())
            .await
            .unwrap();
    }
    drop(store);
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(&preferences.path),
    )
    .await
    .unwrap();
    let damaged = sqlx::query(
        "UPDATE workspace_defaults SET workspace_id='broken' WHERE folder_path IS NOT NULL",
    )
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(damaged.rows_affected(), 1);
    db.close().await.unwrap();
    let result = fixture
        .drive(
            resolve_new(
                &registrar.calls,
                &fixture.link(),
                Some(&preferences),
                &cwd,
                fixture.clock.as_ref(),
            ),
            |call| {
                let CentralCall::ReadMachineWorkspaces(request) = call else {
                    panic!("unexpected call")
                };
                CentralCallReply::ReadMachineWorkspaces(fleet_rpc::Envelope {
                    target: request.target.clone(),
                    body: MachineWorkspacesReply::Answered {
                        workspaces: (1..=2)
                            .map(|n| MachineWorkspace {
                                workspace_id: workspace(n),
                                name: format!("workspace-{n}").try_into().unwrap(),
                            })
                            .collect(),
                    },
                })
            },
        )
        .await;
    assert_eq!(result, Err(WorkspaceSelectionError::Storage));
}
