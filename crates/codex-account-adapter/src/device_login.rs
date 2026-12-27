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
    OnboardingChallenge, WaitEnd,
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
    /// Ends with an error once `given_up` does, and then only after its program is gone.
    pub async fn start(
        homes: CodexHomeManager,
        profile: AccountProfile,
        executable: PathBuf,
        clock: Arc<dyn RuntimeClock>,
        ceremony: CeremonyId,
        lifetime: Duration,
        given_up: impl Future<Output = ()>,
    ) -> Result<(Self, OnboardingChallenge), Error> {
        if profile.auth_method != HarnessAuthMethod::OAuth {
            return Err(Error::UnsupportedAuthMethod);
        }
        tokio::pin!(given_up);
        let locked = tokio::select! {
            biased;
            () = &mut given_up => return Err(Error::TransportUnavailable),
            locked = homes.lock_prepared(&profile, WaitEnd::UntilFree, clock.as_ref()) => locked?,
        };
        let home = locked.home.clone();
        home.refuse_running_server().await?;
        // Kept outside the start, so a start that fails gives it back after its program.
        let mut locked = Some(locked);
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
            // From here on the socket is taken. The person may need long for the code, and
            // whoever comes meanwhile finds this server there.
            drop(locked.take());
            let (id, challenge) = adapter
                .start_connected_device_login(&mut connection, ceremony)
                .await?;
            Ok::<_, Error>((connection, id, challenge))
        };
        let started = tokio::select! {
            biased;
            () = &mut given_up => Err(Error::TransportUnavailable),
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
        let homes = self.homes.clone();
        let clock = self.clock.clone();
        let profile = self.profile.clone();
        let probe = self.finish_until(std::future::pending()).await?;
        let _guard = homes.lock_for_save(&profile, clock.as_ref()).await?;
        Ok(probe)
    }

    pub async fn finish_until(
        mut self,
        stop: impl Future<Output = ()>,
    ) -> Result<AuthProbeResult, Error> {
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
        let profile = self.profile.clone();
        self.cancel().await?;
        wire::map_account_read(
            outcome?,
            profile.local_principal_digest.as_ref(),
            profile
                .principal_slot_id
                .ok_or(Error::TransportUnavailable)?,
        )
    }
}

#[cfg(test)]
#[path = "device_login_test.rs"]
mod tests;
