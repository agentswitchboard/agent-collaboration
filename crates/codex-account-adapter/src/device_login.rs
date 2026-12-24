use crate::{
    CodexAccountAdapter, CodexAdapterError as Error, CodexHomeManager, CodexRpcTransport,
    CodexTransportConnector, DirectoryLockGuard, UnixSocketCodexConnector,
    UnixSocketCodexTransport, build_launch_spec,
    transport::request_typed,
    wire::{self, CodexWireNotification},
};
use router_clock::{RuntimeClock, timeout};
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
    _guard: DirectoryLockGuard,
    clock: Arc<dyn RuntimeClock>,
    lifetime: Duration,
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
        let (homes, profile, home, guard) = tokio::task::spawn_blocking(move || {
            let (home, guard) = homes.prepare_locked_profile_home(&profile)?;
            Ok::<_, Error>((homes, profile, home, guard))
        })
        .await
        .map_err(|_| Error::TransportUnavailable)??;
        let connector = UnixSocketCodexConnector::new(clock.clone(), lifetime);
        let adapter = CodexAccountAdapter::new(
            homes,
            UnixSocketCodexConnector::new(clock.clone(), lifetime),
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
                if let Ok(transport) = connector.connect(&home).await {
                    break transport;
                }
                clock.sleep_for(Duration::from_millis(50)).await;
            };
            let (id, challenge) = adapter
                .start_connected_device_login(&mut connection, ceremony)
                .await?;
            Ok::<_, Error>((connection, id, challenge))
        };
        let started = tokio::select! {
            result=timeout(clock.as_ref(),Duration::from_secs(20),startup)=>result.unwrap_or(Err(Error::RequestTimedOut)),
            _=child.wait()=>Err(Error::TransportUnavailable),
        };
        match started {
            Ok((connection, login_id, challenge)) => Ok((
                Self {
                    child,
                    connection,
                    login_id,
                    profile,
                    _guard: guard,
                    clock,
                    lifetime,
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
        self.finish_until(std::future::pending()).await
    }

    pub async fn finish_until(
        mut self,
        stop: impl Future<Output = ()>,
    ) -> Result<AuthProbeResult, Error> {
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
                    return wire::map_account_read(
                        response,
                        self.profile.local_principal_digest.as_ref(),
                        self.profile
                            .principal_slot_id
                            .ok_or(Error::TransportUnavailable)?,
                    );
                }
            }
            Err(Error::TransportUnavailable)
        };
        let outcome = tokio::select! {
            ()=stop=>Err(Error::TransportUnavailable),
            result=timeout(self.clock.as_ref(),self.lifetime,work)=>result.unwrap_or(Err(Error::RequestTimedOut)),
            _=self.child.wait()=>Err(Error::TransportUnavailable),
        };
        self.cancel().await?;
        outcome
    }
}

#[cfg(test)]
#[path = "device_login_test.rs"]
mod tests;
