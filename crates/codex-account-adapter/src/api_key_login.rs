//! Native CLI login writes the private file consumed by this profile's app-server.
use crate::{
    CodexAdapterError as Error, CodexHomeManager, auth_file_watcher::verify_api_key_file,
    launch_spec::launch_environment, wire::validate_api_key,
};
use router_clock::{RuntimeClock, timeout};
use std::{
    fs::{self, Metadata},
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::Path,
    process::Stdio,
    time::Duration,
};
use switchboard_account_contracts::{AccountProfile, HarnessAuthMethod};
use tokio::{io::AsyncWriteExt, process::Command};
use zeroize::Zeroizing;

fn same_auth_revision(before: &Metadata, after: &Metadata) -> bool {
    before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
}

impl CodexHomeManager {
    pub fn confirm_api_key_sign_in(
        profile: &AccountProfile,
    ) -> Result<switchboard_account_contracts::AuthProbeResult, Error> {
        if profile.auth_method != HarnessAuthMethod::ApiKey {
            return Err(Error::UnsupportedAuthMethod);
        }
        Ok(
            switchboard_account_contracts::AuthProbeResult::Authenticated {
                local_digest: Self::api_key_principal(profile.profile_id)?,
                principal_slot_id: profile
                    .principal_slot_id
                    .ok_or(Error::TransportUnavailable)?,
                auth_mode: "apiKey".to_owned(),
                plan_type: None,
            },
        )
    }

    pub(crate) fn api_key_principal(
        id: switchboard_account_contracts::AccountProfileId,
    ) -> Result<switchboard_account_contracts::LocalPrincipalDigest, Error> {
        switchboard_account_contracts::LocalPrincipalDigest::try_from(format!(
            "codex-api-key:{}",
            String::from(id)
        ))
        .map_err(|_| Error::TransportUnavailable)
    }

    /// Pass the key only through stdin. Keep the profile lock until the child has
    /// exited and the newly written credential has been checked on disk.
    pub async fn login_with_api_key(
        &self,
        profile: &AccountProfile,
        executable: &Path,
        key: &str,
        clock: &dyn RuntimeClock,
        budget: Duration,
    ) -> Result<(), Error> {
        self.login_with_api_key_until(
            profile,
            executable,
            key,
            clock,
            budget,
            std::future::pending(),
        )
        .await
    }

    pub async fn login_with_api_key_until(
        &self,
        profile: &AccountProfile,
        executable: &Path,
        key: &str,
        clock: &dyn RuntimeClock,
        budget: Duration,
        stop: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        if profile.auth_method != HarnessAuthMethod::ApiKey {
            return Err(Error::UnsupportedAuthMethod);
        }
        validate_api_key(key)?;
        let manager = self.clone();
        let profile = profile.clone();
        let (home, _lock, before) = tokio::task::spawn_blocking(move || {
            let (home, guard) = manager.prepare_locked_profile_home(&profile)?;
            let before = match fs::symlink_metadata(home.root_dir.join("auth.json")) {
                Ok(metadata) => Some(metadata),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(Error::Io(error)),
            };
            Ok((home, guard, before))
        })
        .await
        .map_err(|_| Error::TransportUnavailable)??;
        let mut child = Command::new(executable)
            .args(["login", "--with-api-key"])
            .env_clear()
            .envs(launch_environment(std::env::vars_os(), &home.root_dir))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let outcome = tokio::select! {
            biased;
            ()=stop=>{child.kill().await?;return Err(Error::TransportUnavailable);}
            result=timeout(clock,budget,async {
            let mut input = child.stdin.take().ok_or(Error::TransportUnavailable)?;
            input.write_all(key.as_bytes()).await?;
            drop(input);
            child.wait().await.map_err(Error::Io)
        })=>result,
        };
        match outcome {
            Ok(Ok(status)) if status.success() => {}
            Ok(Ok(_)) => {
                return Err(Error::AdoptionFailed {
                    reason: "Codex API key login failed",
                });
            }
            Ok(Err(_)) | Err(_) => {
                // The write can also stall if the executable never reads its stdin.
                timeout(clock, budget, child.kill())
                    .await
                    .map_err(|_| Error::RequestTimedOut)??;
                return Err(if outcome.is_err() {
                    Error::RequestTimedOut
                } else {
                    Error::TransportUnavailable
                });
            }
        }
        let after = verify_api_key_file(
            home.root_dir.join("auth.json"),
            Some(Zeroizing::new(key.to_owned())),
        )
        .await?;
        if before
            .as_ref()
            .is_some_and(|previous| same_auth_revision(previous, &after))
        {
            return Err(Error::AdoptionFailed {
                reason: "Codex did not update the API key file",
            });
        }
        Ok(())
    }
}
