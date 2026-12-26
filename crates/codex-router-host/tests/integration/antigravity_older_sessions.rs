//! Antigravity sessions from before managed accounts, after accounts are switched on: they
//! go on where they were, on the account of the older pool that their row names.
use super::{launch_cases::insert_unpinned_session, *};

impl Rig {
    async fn start_with_accounts(&self) -> Running {
        let owner = new_identity(self.clock.utc_now()).unwrap().to_string();
        let mut inputs = self.inputs();
        inputs.owner_human_id = Some(owner.try_into().unwrap());
        let host = Box::pin(CollaborationRuntime::start_with_account_providers(
            inputs,
            self.clock.clone(),
            Some(self.path().join("router")),
            vec![self.launch_with_accounts()],
        ))
        .await
        .unwrap();
        self.connect(host).await
    }
    /// The older pool's program knows only its own folders. The run that tells what the
    /// program can do gets one that answers in any folder.
    fn launch_with_accounts(&self) -> ExternalProviderStartup {
        let signed_out = self.path().join("signed-out-agent.ts");
        let node = node_test_fixture::node_executable().unwrap();
        fs::write(
            &signed_out,
            include_str!("harness_accounts/account-session-agent.ts"),
        )
        .unwrap();
        let program = self.path().join("agy-with-accounts");
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n*capability-home*) exec '{}' '{}' \"$@\" ;;\n*) exec '{}' \"$@\" ;;\nesac\n",
            node.display(),
            signed_out.display(),
            self.path().join("agy").display(),
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        let ExternalProviderStartup::Launch(mut binding) = self.launch() else {
            panic!("the rig launches a program")
        };
        binding.launch.executable = program;
        ExternalProviderStartup::Launch(binding)
    }
    /// How often a program ran under each account of the older pool.
    fn starts(&self) -> [usize; 2] {
        [0, 1].map(|index| {
            let starts = fs::read_to_string(self.profile(index).join("starts"));
            starts.unwrap_or_default().lines().count()
        })
    }
}

async fn try_load(running: &Running, target: &SessionRef) -> Result<(), String> {
    let loaded = submit_provider_load(
        &running.client,
        ConversationLoadRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: None,
            working_directory: running.cwd.clone(),
            requested_by: running.actor.clone().into(),
            approver: running.actor.clone().into(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
        },
    );
    loaded.await.map(drop).map_err(|error| format!("{error:?}"))
}

/// No managed account is signed in. The older session needs none: its own old account
/// starts when it is opened, and only that one.
#[tokio::test]
async fn an_older_session_goes_on_with_its_old_account_when_accounts_are_on() {
    let rig = Rig::new().await;
    fs::create_dir(rig.path().join("router")).unwrap();
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    fs::set_permissions(rig.path().join("router"), private).unwrap();
    let off = rig.start().await;
    let created = OperationId::generate();
    submit_provider_create(&off.client, off.create(created.clone()))
        .await
        .unwrap();
    let older = rig.pinned(&created, 0).await;
    off.host.shutdown().await.unwrap();
    let without_account = insert_unpinned_session(&rig, &older).await;
    let before = rig.starts();

    let on = rig.start_with_accounts().await;
    assert_eq!(rig.starts(), before, "nothing needs the old pool yet");
    let refused = try_load(&on, &without_account).await.unwrap_err();
    assert!(
        refused
            .contains("This session was made before Router accounts and cannot be continued yet."),
        "{refused}"
    );
    assert_eq!(rig.starts(), before);

    on.load(&older).await;
    submit_provider_prompt(&on.client, on.prompt(&older))
        .await
        .unwrap();
    assert_eq!(rig.starts(), [before[0] + 1, before[1]]);
    let mut store = rig.store().await;
    let row = store.session_record(&older).await.unwrap().unwrap();
    assert_eq!(row.antigravity_account_id, Some(rig.accounts[0]));
    assert_eq!(row.account_profile_id, None);
    store.close().await.unwrap();
    on.host.shutdown().await.unwrap();
}
