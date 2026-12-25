use crate::{
    CodexAccountAdapter, CodexAdapterError as Error, CodexHomeManager, CodexRpcTransport,
    CodexTransportConnector, UnixSocketCodexConnector, UnixSocketCodexTransport, build_launch_spec,
    transport::request_typed,
    wire::{self, CodexWireNotification},
};
use router_clock::RuntimeClock;
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountProfile, AuthProbeResult, CeremonyId, DoorEpoch, HarnessAuthMethod, LaunchMode,
    OnboardingChallenge,
};
use tokio::process::{Child, Command};

pub struct CodexDeviceLogin {
    child: Child,
    connection: UnixSocketCodexTransport,
    login_id: String,
    profile: AccountProfile,
    homes: CodexHomeManager,
    clock: Arc<dyn RuntimeClock>,
}

fn apply_login_environment(command: &mut Command, spec: &crate::CodexLaunchSpec) {
    command
        .env_clear()
        .envs(spec.environment.iter().map(|(name, value)| (name, value)));
}

impl CodexDeviceLogin {
    pub async fn start(
        homes: CodexHomeManager,
        profile: AccountProfile,
        executable: PathBuf,
        clock: Arc<dyn RuntimeClock>,
        ceremony: CeremonyId,
        lifetime: Duration,
    ) -> Result<(Self, OnboardingChallenge), Error> {
        if profile.auth_method != HarnessAuthMethod::OAuth {
            return Err(Error::UnsupportedAuthMethod);
        }
        let home = homes
            .sync_profile_with_retry(&profile, clock.as_ref())
            .await?
            .home;
        let connector = UnixSocketCodexConnector::for_login(clock.clone());
        let adapter = CodexAccountAdapter::new(
            homes.clone(),
            UnixSocketCodexConnector::for_login(clock.clone()),
            clock.clone(),
            executable.clone(),
            false,
            lifetime,
        );
        let spec = build_launch_spec(
            &executable,
            &home,
            DoorEpoch::initial()
                .next()
                .ok_or(Error::TransportUnavailable)?,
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
        let startup = async {
            let mut connection = loop {
                match connector.connect(&home).await {
                    Ok(transport) => break transport,
                    Err(Error::TransportUnavailable) => {
                        clock.sleep_for(Duration::from_millis(50)).await
                    }
                    Err(error) => return Err(error),
                }
            };
            let (id, challenge) = adapter
                .start_connected_device_login(&mut connection, ceremony)
                .await?;
            Ok::<_, Error>((connection, id, challenge))
        };
        let started = tokio::select! {
            result=startup=>result,
            _=child.wait()=>Err(Error::TransportUnavailable),
        };
        match started {
            Ok((connection, login_id, challenge)) => Ok((
                Self {
                    child,
                    connection,
                    login_id,
                    profile,
                    homes,
                    clock,
                },
                challenge,
            )),
            Err(e) => {
                let _ = child.start_kill();
                child.wait().await?;
                Err(e)
            }
        }
    }

    pub async fn cancel(mut self) -> Result<(), Error> {
        let _ = self.child.start_kill();
        self.child.wait().await?;
        Ok(())
    }

    pub async fn finish(self) -> Result<AuthProbeResult, Error> {
        self.finish_until(std::future::pending())
            .await
            .map(|(probe, _guard)| probe)
    }

    pub async fn finish_until(
        mut self,
        stop: impl Future<Output = ()>,
    ) -> Result<
        (
            AuthProbeResult,
            switchboard_credential_custody::ProfileSaveGuard,
        ),
        Error,
    > {
        tokio::pin!(stop);
        let work = async {
            while let Some(event) = self.connection.next_notification().await? {
                if let CodexWireNotification::LoginCompleted(done) = event {
                    if done.login_id.flatten().as_deref() != Some(self.login_id.as_str()) {
                        continue;
                    }
                    if !done.success || done.error.is_some() {
                        return Err(Error::TransportUnavailable);
                    }
                    let response = request_typed(
                        &mut self.connection,
                        wire::encode_account_read_params(false),
                    )
                    .await?;
                    return Ok(response);
                }
            }
            Err(Error::TransportUnavailable)
        };
        let outcome = tokio::select! {
            ()=&mut stop=>Err(Error::TransportUnavailable),
            result=work=>result,
            _=self.child.wait()=>Err(Error::TransportUnavailable),
        };
        let homes = self.homes.clone();
        let clock = self.clock.clone();
        let profile = self.profile.clone();
        self.cancel().await?;
        let response = outcome?;
        let guard = tokio::select! {
            () = &mut stop => return Err(Error::TransportUnavailable),
            guard = homes.lock_for_save(&profile,clock.as_ref()) => guard?,
        };
        let probe = wire::map_account_read(
            response,
            profile.local_principal_digest.as_ref(),
            profile
                .principal_slot_id
                .ok_or(Error::TransportUnavailable)?,
        )?;
        Ok((probe, guard))
    }
}

#[cfg(test)]
#[path = "device_login_test.rs"]
mod tests;
