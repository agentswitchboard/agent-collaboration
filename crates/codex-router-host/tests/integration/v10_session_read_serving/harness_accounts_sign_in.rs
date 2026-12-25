//! One authenticated Host and its production message system over a real loopback Mac link.
use super::*;
use central_link_protocol::person_link_rpc::{
    CeremonyIdWire, MachineOnboardingRefusal, OnboardingChallengeWire as Challenge,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use workspace_ids::MachineId;

const CLAUDE_URI: &str = "https://claude.ai/oauth/authorize?state=claude-fixture";
const AGY_URI: &str = "https://accounts.google.com/o/oauth2/auth?state=agy-fixture";
const SECRET: &str = "fixture-handoff-canary";

fn executable(path: &Path, body: String) {
    fs::create_dir_all(path.parent().expect("executable folder"))
        .expect("create fixture directory");
    fs::write(path, body).expect("write stand-in");
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("executable stand-in");
}

fn stand_ins(root: &Path) -> (PathBuf, PathBuf) {
    let claude = root.join("claude");
    let agy = root.join("agy");
    let root = root.display();
    executable(
        &claude,
        format!(
            r#"#!/bin/sh
case "$CLAUDE_CONFIG_DIR" in '{root}'/accounts/claude/*/config) ;; *) exit 2 ;; esac
[ -d "$CLAUDE_CONFIG_DIR" ] || exit 2
case "$#:$*" in
"3:auth login --claudeai")
    [ "$BROWSER" = /usr/bin/true ] || exit 2
    echo "$$" > '{root}/browser-pid'
    echo "$CLAUDE_CONFIG_DIR" > '{root}/browser-dir'
    echo 'https://example.invalid/help'
    echo '{CLAUDE_URI}'
    read -r code
    [ "$code" = claude-fixture ] || exit 2
    touch "$CLAUDE_CONFIG_DIR/logged-in" ;;
"3:auth status --json")
    if [ "$CLAUDE_CODE_OAUTH_TOKEN" = '{SECRET}' ]; then method=oauth_token
    elif [ "$ANTHROPIC_API_KEY" = '{SECRET}' ]; then method=api_key
    elif [ -f "$CLAUDE_CONFIG_DIR/logged-in" ]; then method=claudeai
    else exit 2; fi
    printf '{{"loggedIn":true,"authMethod":"%s","apiProvider":"firstParty"}}\n' "$method" ;;
"2:auth logout")
    echo "$CLAUDE_CONFIG_DIR" > '{root}/logout'
    if [ -e '{root}/hold-logout' ]; then kill -STOP "$$"; fi ;;
*) exit 2 ;;
esac
"#
        ),
    );
    executable(
        &agy,
        format!(
            r#"#!/bin/sh
case "$HOME" in '{root}'/accounts/antigravity/*/.probe-home) ;; *) exit 2 ;; esac
[ -d "$HOME" ] && [ "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = 1 ] || exit 2
case "$#:$*" in
"2:login --no-browser")
    [ "$BROWSER" = /usr/bin/true ] || exit 2
    echo 'https://example.invalid/help'
    echo '{AGY_URI}'
    read -r code
    [ "$code" = agy-fixture ] || exit 2
    touch "$HOME/logged-in" ;;
"2:login --status")
    if [ "$GEMINI_API_KEY" = '{SECRET}' ]; then echo 'not signed in'; exit 1; fi
    [ -f "$HOME/logged-in" ] || exit 2
    echo 'Signed in as synthetic-user (Google OAuth)' ;;
"2:usage --json")
    if [ -e '{root}/hold-quota' ]; then echo "$$" > '{root}/quota-pid'; kill -STOP "$$"; fi
    echo '{{}}' ;;
*) exit 2 ;;
esac
"#
        ),
    );
    (claude, agy)
}

#[path = "harness_accounts_device.rs"]
mod device;

struct Journey {
    central: MachineLinkFixture,
    machine: MachineId,
    runtime: CollaborationRuntime,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

impl Journey {
    async fn start(enabled: bool) -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
        let central = central_with_ticket_key(clock.clone()).await;
        let dir = tempfile::Builder::new()
            .prefix("ha-")
            .tempdir_in("/tmp")
            .expect("short sockets");
        let (enrolled, machine) = enroll_mac(
            &central,
            dir.path(),
            clock.clone(),
            Some(OWNER.parse().expect("owner")),
        )
        .await;
        let root = enrolled.root().to_owned();
        let (claude, agy) = stand_ins(&root);
        device::install(&root);
        let proofs =
            LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw()).expect("proofs");
        let inputs = CollaborationRuntimeInputs {
            directory: private_directory(&root.join("c")),
            codex_home: root.join("codex"),
            backend_socket: dir.path().join("b.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: None,
            peer_registry_directory: Some(root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: None,
            mcp_stdio_bridge: None,
        };
        let start = MessageSystemTestStart {
            router_root: root.clone(),
            message_system: message_system_fixture(
                Arc::new(enrolled),
                loopback_link(&central),
                clock.clone(),
            )
            .with_account_executables(claude, agy),
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(FixtureSessionKey),
            )),
        };
        let runtime = if enabled {
            CollaborationRuntime::start_authenticated_account_fixture(inputs, start, clock).await
        } else {
            CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
                inputs,
                vec![],
                start,
                clock,
            )
            .await
        }
        .expect("start authenticated Host");
        Self {
            central,
            machine,
            runtime,
            root,
            _dir: dir,
        }
    }

    async fn begin(
        &self,
        harness: &str,
        method: &str,
        label: &str,
        serial: u32,
    ) -> MachineOnboardingReply {
        owner_call(&self.central,json!({"operation":"begin","operationId":format!("019f0000-0000-7000-8000-{serial:012x}"),
            "machineId":self.machine,"harness":harness,"method":method,"profileLabel":label,"targetProfileId":null,"expiresInSeconds":60})).await
    }

    async fn status(&self, id: &CeremonyIdWire) -> MachineOnboardingReply {
        owner_call(
            &self.central,
            json!({"operation":"readStatus","ceremonyId":id}),
        )
        .await
    }

    async fn challenge(
        &self,
        harness: &str,
        method: &str,
        label: &str,
        serial: u32,
    ) -> (CeremonyIdWire, Box<Challenge>) {
        let MachineOnboardingReply::Status { ceremony_id, .. } =
            self.begin(harness, method, label, serial).await
        else {
            panic!("Begin refused for {harness} {method}")
        };
        for n in 0..1200 {
            match self.status(&ceremony_id).await {
                MachineOnboardingReply::Status {
                    challenge: Some(value),
                    ..
                } => return (ceremony_id, value),
                MachineOnboardingReply::Status {
                    state: OnboardingCeremonyStateWire::PendingChallenge,
                    ..
                } => {}
                MachineOnboardingReply::Refused { .. } | MachineOnboardingReply::Status { .. } => {
                    panic!("challenge unavailable for {harness} {method}")
                }
            }
            if n % 20 == 19 {
                self.central
                    .clock
                    .advance(Duration::from_millis(50))
                    .expect("advance connector");
            }
            tokio::task::yield_now().await;
        }
        panic!("challenge never arrived")
    }

    async fn key(&self) -> String {
        let organization = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .expect("organization");
        let rows = organization
            .runtime()
            .statement_host()
            .read(Statement {
                sql: "SELECT ml_dsa_65_public_key_b64 FROM machine_handoff_keys WHERE machine_id=?",
                args: vec![SqlValue::Text(self.machine.as_str().into())],
            })
            .await
            .expect("read key");
        let Some(SqlValue::Text(key)) = rows.rows.first().and_then(|row| row.first()) else {
            panic!("missing key")
        };
        key.clone()
    }
    async fn complete(&self, harness: &str, method: &str, serial: u32) {
        let label = format!("fixture-{serial}");
        let (id, challenge) = self.challenge(harness, method, &label, serial).await;
        let secret = match challenge.as_ref() {
            Challenge::SealedMachineHandoff {
                authorization_uri, ..
            } if method == "browserCodePaste" => {
                let (address, code) = if harness == "claude" {
                    (CLAUDE_URI, "claude-fixture")
                } else {
                    (AGY_URI, "agy-fixture")
                };
                assert!(authorization_uri.as_deref() == Some(address));
                code
            }
            Challenge::SealedMachineHandoff {
                authorization_uri, ..
            } => {
                assert!(authorization_uri.is_none());
                SECRET
            }
            Challenge::SignedDeviceCode { user_code, .. } => {
                assert!(user_code.as_str() == "DEVICE-FIXTURE");
                ""
            }
            Challenge::LocalCliInstruction { .. } => panic!("local hint escaped"),
        };
        let envelope = switchboard_harness_account_link::test_support::answer(
            &self.key().await,
            &challenge,
            secret,
        )
        .expect("authenticate challenge");
        if let Some(envelope) = envelope {
            let answer=owner_call(&self.central,json!({"operation":"submitEnvelope","operationId":format!("019f0000-0000-7000-8001-{serial:012x}"),"ceremonyId":id,"envelope":envelope})).await;
            assert!(matches!(answer, MachineOnboardingReply::Status { .. }));
        } else {
            tokio::net::UnixStream::connect(self.root.join("device-release"))
                .await
                .expect("authorize device");
        }
        for _ in 0..1000 {
            if let MachineOnboardingReply::Status {
                state, challenge, ..
            } = self.status(&id).await
            {
                assert!(!matches!(
                    state,
                    OnboardingCeremonyStateWire::Failed | OnboardingCeremonyStateWire::Expired
                ));
                if state == OnboardingCeremonyStateWire::Completed {
                    assert!(challenge.is_none());
                    self.expect_snapshot(harness, &label).await;
                    return;
                }
            }
            tokio::task::yield_now().await;
        }
        panic!("sign-in did not complete")
    }

    async fn expect_snapshot(&self, harness: &str, label: &str) {
        let org = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .expect("organization");
        for n in 0..600 {
            if n % 40 == 0 {
                self.central
                    .clock
                    .advance(Duration::from_secs(2))
                    .expect("publisher");
            }
            let rows=org.runtime().statement_host().read(Statement{sql:"SELECT snapshot_json FROM machine_harness_snapshots WHERE machine_id=? AND harness=?",args:vec![SqlValue::Text(self.machine.as_str().into()),SqlValue::Text(harness.into())]}).await.expect("read published profiles");
            if let Some(SqlValue::Text(body)) = rows.rows.first().and_then(|row| row.first()) {
                for canary in [
                    SECRET,
                    CLAUDE_URI,
                    AGY_URI,
                    "DEVICE-FIXTURE",
                    "synthetic-user",
                    "localPrincipalDigest",
                ] {
                    assert!(!body.contains(canary));
                }
                let snapshot: central_link_protocol::person_link_rpc::MachineHarnessSnapshotWire =
                    serde_json::from_str(body).expect("wire snapshot");
                if snapshot
                    .profiles
                    .iter()
                    .any(|p| p.label.as_str() == label && p.principal_slot_id.is_some())
                {
                    return;
                }
            }
        }
        panic!("saved profile absent from snapshot")
    }
    async fn close(self) {
        self.runtime.shutdown().await.expect("Host shutdown");
        self.central.close().await.expect("Central shutdown");
    }
}

#[tokio::test]
async fn all_seven_sign_in_paths_reach_a_new_snapshot() {
    let journey = Journey::start(true).await;
    published(&journey.central, &journey.machine, None).await;
    for (kind, method, n) in [
        ("claude", "browserCodePaste", 1),
        ("claude", "setupToken", 2),
        ("claude", "nativeApiKey", 3),
        ("antigravity", "browserCodePaste", 4),
        ("antigravity", "nativeApiKey", 5),
        ("codex", "nativeApiKey", 6),
        ("codex", "deviceCode", 7),
    ] {
        journey.complete(kind, method, n).await;
    }
    journey.close().await;
}

#[tokio::test]
async fn reconnect_does_not_hold_the_challenge_behind_a_stalled_quota_read() {
    let mut journey = Journey::start(true).await;
    published(&journey.central, &journey.machine, None).await;
    journey.complete("antigravity", "nativeApiKey", 10).await;
    let before = read_snapshots(&journey.central, &journey.machine).await;
    fs::write(journey.root.join("hold-quota"), "").expect("hold usage");
    journey.central.interrupt_link().await.expect("disconnect");
    use switchboard_account_contracts::{AccountHarnessKind, AccountProfileStorePort};
    let controller = journey
        .runtime
        .harness_accounts()
        .expect("accounts")
        .controller();
    let profiles = controller
        .store()
        .list_profiles(AccountHarnessKind::Antigravity)
        .await
        .expect("Antigravity profiles");
    let profile = profiles.first().expect("signed-in account");
    controller
        .set_weekly_floor(profile.profile_id, Some(400))
        .await
        .expect("offline policy");
    // Let the check armed by the sign-in fall due while disconnected. The
    // reconnect must publish cached state and release reports before quota I/O.
    journey
        .central
        .clock
        .advance(Duration::from_secs(301))
        .expect("armed check due");
    journey.central.resume_link().await.expect("reconnect");
    published(
        &journey.central,
        &journey.machine,
        Some((&before, "antigravity")),
    )
    .await;
    for _ in 0..5000 {
        if journey.root.join("quota-pid").exists() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(journey.root.join("quota-pid").exists());
    let (id, _) = journey
        .challenge("claude", "browserCodePaste", "pending", 11)
        .await;
    assert!(matches!(
        journey.begin("claude", "setupToken", "second", 12).await,
        MachineOnboardingReply::Refused {
            reason: MachineOnboardingRefusal::CeremonyAlreadyActive {}
        }
    ));
    let pid = fs::read_to_string(journey.root.join("browser-pid")).expect("browser pid");
    let pid = rustix::process::Pid::from_raw(pid.trim().parse().expect("pid")).expect("child");
    let path = fs::read_to_string(journey.root.join("browser-dir")).expect("browser config");
    journey
        .central
        .clock
        .advance(Duration::from_secs(61))
        .expect("deadline");
    assert!(matches!(
        journey.status(&id).await,
        MachineOnboardingReply::Status {
            state: OnboardingCeremonyStateWire::Expired,
            ..
        }
    ));
    for _ in 0..5000 {
        if !Path::new(path.trim()).exists() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(!Path::new(path.trim()).exists());
    assert!(journey.root.join("logout").is_file());
    assert_eq!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH)
    );
    journey.close().await;
}

#[path = "harness_accounts_sync.rs"]
mod sync;

#[tokio::test]
async fn cancel_and_new_begin_finish_while_the_old_discard_waits_on_logout() {
    let journey = Journey::start(true).await;
    published(&journey.central, &journey.machine, None).await;
    fs::write(journey.root.join("hold-logout"), "").expect("hold logout");
    let (first, _) = journey
        .challenge("claude", "browserCodePaste", "first", 81)
        .await;
    let cancelled=owner_call(&journey.central,json!({"operation":"cancel","operationId":"019f0000-0000-7000-8000-00000000da88","ceremonyId":first})).await;
    assert!(matches!(
        cancelled,
        MachineOnboardingReply::Status {
            state: OnboardingCeremonyStateWire::Cancelled,
            ..
        }
    ));
    for _ in 0..5000 {
        if journey.root.join("logout").is_file() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(journey.root.join("logout").is_file());
    let before = journey.central.clock.monotonic_now();
    let replacement = journey
        .begin("claude", "setupToken", "replacement", 82)
        .await;
    assert!(matches!(replacement, MachineOnboardingReply::Status { .. }));
    assert_eq!(before, journey.central.clock.monotonic_now());
    journey
        .central
        .clock
        .advance(Duration::from_secs(11))
        .expect("logout budget");
    journey.close().await;
}
