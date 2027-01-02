#![deny(clippy::wildcard_enum_match_arm)]
use super::{Accounts, HarnessAccountCommandError as Error, codex::entropy};
use codex_account_adapter::{
    CodexAccountAdapter, CodexHomeManager, CodexRpcTransport, CodexTransportConnector,
    ProfileHomeSpec, UnixSocketCodexConnector, wire::CodexWireNotification,
};
use codex_native_integration::CodexPaths;
use router_clock::timeout;
use std::{io::Write, path::PathBuf, process::Stdio, time::Duration};
use switchboard_account_contracts::{
    AccountDirectoryLockPort, AccountProfileId, CeremonyId, CredentialClass, DoorEpoch, LaunchMode,
    OnboardingChallenge, ProfileHomeKind,
};
use tokio::process::Command;

const DEVICE_CODE_LIFETIME: Duration = Duration::from_secs(900);
const STARTUP_BUDGET: Duration = Duration::from_secs(20);

fn apply_login_environment(command: &mut Command, spec: &codex_account_adapter::CodexLaunchSpec) {
    command
        .envs(spec.environment.iter().map(|(name, value)| (name, value)))
        .env_remove("OPENAI_API_KEY")
        .env_remove("OPENAI_BASE_URL")
        .env_remove("CODEX_API_KEY");
    codex_native_integration::strip_rex_env_tokio(command);
}

impl Accounts {
    pub(super) async fn login(
        &self,
        id: AccountProfileId,
        executable: Option<PathBuf>,
        out: &mut (impl Write + Send),
        json: bool,
    ) -> Result<(), Error> {
        let profile = self.profile(id).await?;
        if profile.home == ProfileHomeKind::DefaultHome {
            return Err(Error::DefaultHomeDisabled);
        }
        if !matches!(profile.credential, CredentialClass::Personal { .. }) {
            return Err(Error::LoginFailed);
        }
        let homes = CodexHomeManager::for_router_root(&self.root, self.default_home.clone())?;
        let _lock = homes.lock_directory(&profile).await?;
        let home = homes.prepare_profile_home(&profile)?;
        let executable = executable.unwrap_or_else(|| {
            let managed =
                CodexPaths::from_codex_home(self.default_home.clone()).managed_executable();
            if managed.is_file() {
                managed
            } else {
                "codex".into()
            }
        });
        let connector = UnixSocketCodexConnector::new(self.clock.clone(), DEVICE_CODE_LIFETIME);
        let adapter = CodexAccountAdapter::new(
            homes,
            connector,
            self.clock.clone(),
            executable.clone(),
            false,
            DEVICE_CODE_LIFETIME,
        );
        let epoch = DoorEpoch::initial().next().ok_or(Error::LoginFailed)?;
        // Device login bootstraps the isolated personal home before a session exists.
        let spec = codex_account_adapter::build_launch_spec(
            &executable,
            &home,
            epoch,
            LaunchMode::Create,
            false,
        );
        let mut command = Command::new(&spec.executable);
        apply_login_environment(&mut command, &spec);
        let mut child = command
            .args(spec.arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let result = tokio::select! {
            result=self.device_challenge(&adapter,&home,out,json)=>result,
            _=child.wait()=>Err(Error::ChildExited),
        };
        let kill = child.start_kill();
        child.wait().await?;
        result?;
        kill?;
        Ok(())
    }

    async fn device_challenge(
        &self,
        adapter: &CodexAccountAdapter<UnixSocketCodexConnector>,
        home: &ProfileHomeSpec,
        out: &mut (impl Write + Send),
        json: bool,
    ) -> Result<(), Error> {
        let clock = self.clock.as_ref();
        let connector = UnixSocketCodexConnector::new(self.clock.clone(), DEVICE_CODE_LIFETIME);
        let (mut transport, (login_id, challenge)) = timeout(clock, STARTUP_BUDGET, async {
            let mut transport = loop {
                if let Ok(transport) = connector.connect(home).await {
                    break transport;
                }
                clock.sleep_for(Duration::from_millis(50)).await;
            };
            let ceremony = CeremonyId::new_v7(
                clock.utc_now().timestamp_millis().unsigned_abs(),
                entropy()?,
            );
            let challenge = adapter
                .start_connected_device_login(&mut transport, ceremony)
                .await?;
            Ok::<_, Error>((transport, challenge))
        })
        .await
        .map_err(|_| Error::Timeout)??;
        let OnboardingChallenge::DeviceCode {
            verification_uri,
            user_code,
            expires_at_ms,
        } = challenge
        else {
            return Err(Error::LoginFailed);
        };
        if json {
            let output = serde_json::json!({
                "verification_uri": verification_uri,
                "user_code": user_code.as_str(),
                "expires_at_ms": expires_at_ms
            });
            writeln!(out, "{output}")?;
        } else {
            writeln!(
                out,
                "Visit {verification_uri} and enter {}",
                user_code.as_str()
            )?;
        }
        out.flush()?;
        timeout(clock, DEVICE_CODE_LIFETIME, async {
            while let Some(event) = transport.next_notification().await? {
                if let CodexWireNotification::LoginCompleted(done) = event {
                    if done.login_id.flatten().is_some_and(|id| id != login_id) {
                        continue;
                    }
                    return if done.success && done.error.is_none() {
                        Ok(())
                    } else {
                        Err(Error::LoginFailed)
                    };
                }
            }
            Err(Error::ChildExited)
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}

#[cfg(test)]
#[path = "login_test.rs"]
mod tests;
