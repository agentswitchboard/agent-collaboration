//! Local Tokio machine-link integration fixtures.
use crate::{OrganizationSignInLink, TokioWorkspaceHost, WorkspaceLink};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use collaboration_central_conformance::{
    ConformanceResult as Result, session_link_scenarios, signin_fixtures as signed,
};
pub use collaboration_central_core::{FixtureApprovalDecision, SignInTrustSettings};
use fleet_contracts::ProvisionOrganization;
use fleet_contracts::{DeviceLoginDecision, MachineTokenDecision};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
pub use fleet_rpc::CallFailure;
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use std::sync::Arc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub mod harness_handoff;
mod machine_grants;
mod root_owner;
mod session_approvals;
mod ticket_keys;
pub use root_owner::RootOwner;
#[cfg(test)]
#[path = "test_support_test.rs"]
mod tests;

/// The fixture's private sign-in socket, one byte under [`socket_root`].
pub const SIGNIN_SOCKET: &str = "s";

/// A fixture root whose Unix socket paths stay under Darwin's 104-byte
/// `sun_path` (103 bytes plus the terminating NUL) when `TMPDIR` is a deep
/// task-owned directory: no prefix and four random characters, so a socket
/// directly under it adds only `/<4>/s`, 7 bytes, to `TMPDIR`.
pub fn socket_root() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new()
        .prefix("")
        .rand_bytes(4)
        .tempdir()?)
}

/// The enrolled machine on the fixture organization link.
pub const MACHINE_LINK_FIXTURE_MACHINE: &str = "019f0000-0000-7000-8000-00000000ce01";

/// Owns the real loopback link, its stores, and fixture sign-in authority.
pub struct MachineLinkFixture {
    pub host: Arc<TokioWorkspaceHost>,
    pub clock: Arc<ManualClock>,
    pub token: String,
    pub enrollment_id: EnrollmentId,
    pub organization_id: OrganizationId,
    pub signin_socket: std::path::PathBuf,
    signin_link: Option<OrganizationSignInLink>,
    address: std::net::SocketAddr,
    served: Option<ServedLink>,
    keys: signed::SignInKeys,
    /// Whether the host serves the fixture's link-call table, kept for a restart.
    fixture_link_calls: bool,
    _root: tempfile::TempDir,
}

/// Installs the process TLS provider, as every entry does before any client.
/// A host's sign-in key client cannot be built without it.
///
/// # Errors
///
/// Returns the conflict when another provider was installed first.
pub fn install_tls_provider() -> Result<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    Ok(())
}

/// Opens Central's host over the stores under `root`, reopening any organization already on
/// disk, with the fixture's sign-in trust.
async fn open_host(
    root: &std::path::Path,
    clock: Arc<ManualClock>,
    keys: &signed::SignInKeys,
    fixture_link_calls: bool,
) -> Result<Arc<TokioWorkspaceHost>> {
    install_tls_provider()?;
    let host = TokioWorkspaceHost::open_with_signin(
        &root.join("modern"),
        clock,
        SignInTrustSettings {
            issuer: signed::ISSUER.into(),
            audience: signed::AUDIENCE.into(),
            admin_audience: signed::ADMIN_AUDIENCE.into(),
            web_link_audience: signed::WEB_LINK_AUDIENCE.into(),
            cli_link_audience: signed::CLI_LINK_AUDIENCE.into(),
            allowed_web_origin: signed::ALLOWED_WEB_ORIGIN.into(),
            machine_audience: signed::MACHINE_AUDIENCE.into(),
            public_origin: signed::PUBLIC_ORIGIN.into(),
            jwks_url: keys.url.clone(),
            service_id: Some(
                "019f0000-0000-7000-8000-00000000ce05"
                    .to_owned()
                    .try_into()?,
            ),
        },
    )
    .await?;
    Ok(Arc::new(if fixture_link_calls {
        host.with_fixture_link_calls()
    } else {
        host
    }))
}

/// Start a real Tokio Central using the caller's clock and isolated fixture sign-in.
pub async fn start_machine_link_fixture(clock: Arc<ManualClock>) -> Result<MachineLinkFixture> {
    open_machine_link_fixture(clock, true).await
}

/// Start the real link with its default production dispatch table. The
/// machine may use [`session_link_scenarios::SESSION_WORKSPACE`], so its
/// sessions can register (R48).
pub async fn start_session_link_fixture(clock: Arc<ManualClock>) -> Result<MachineLinkFixture> {
    let fixture = open_machine_link_fixture(clock, false).await?;
    fixture
        .host
        .central(&fixture.organization_id)
        .await?
        .runtime()
        .statement_host()
        .run_batch(session_link_scenarios::session_workspace_batch(
            MACHINE_LINK_FIXTURE_MACHINE,
        ))
        .await?;
    Ok(fixture)
}

/// Start the real link with its default production dispatch table and an
/// empty workspace directory, for tests that seed the machine's exact
/// workspaces themselves.
pub async fn start_production_link_fixture(clock: Arc<ManualClock>) -> Result<MachineLinkFixture> {
    open_machine_link_fixture(clock, false).await
}

async fn open_machine_link_fixture(
    clock: Arc<ManualClock>,
    fixture_link_calls: bool,
) -> Result<MachineLinkFixture> {
    let root = socket_root()?;
    let now_seconds = clock.utc_now().timestamp();
    let keys = signed::SignInKeys::start().await?;
    let host = open_host(root.path(), clock.clone(), &keys, fixture_link_calls).await?;
    let organization: OrganizationId = signed::ORGANIZATION.to_owned().try_into()?;
    let runtime = host.central(&organization).await?;
    runtime
        .provision_organization(&ProvisionOrganization {
            organization_id: organization.clone(),
            organization_statement: signed::stamp(signed::ORGANIZATION, now_seconds)?.try_into()?,
        })
        .await?;
    let approval = serde_json::from_value(json!({
        "organizationId": signed::ORGANIZATION, "approver": signed::OWNER,
        "permissionChecked":"machine:enroll", "requestId":"019f0000-0000-7000-8000-00000000ce04",
        "machineId":MACHINE_LINK_FIXTURE_MACHINE, "label":"Link test machine",
        "allowedWorkspaces":[], "approverSecondFactorAt":now_seconds-60,
        "codeExpiresAt":now_seconds+600,
    }))?;
    let DeviceLoginDecision::Approved { enrollment_id, .. } =
        runtime.decide_device_login(&approval).await?
    else {
        return Err("real machine approval refused".into());
    };
    let token =
        mint_enrolled_machine_token(&host, &organization, &enrollment_id, now_seconds).await?;
    let signin_socket = root.path().join(SIGNIN_SOCKET);
    let listener =
        tokio::net::TcpListener::bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let address = listener.local_addr()?;
    let signin_link = OrganizationSignInLink::start(host.clone(), &signin_socket)?;
    let served = ServedLink::serve(host.clone(), listener);
    Ok(MachineLinkFixture {
        host,
        clock,
        token,
        enrollment_id,
        organization_id: organization,
        signin_socket,
        signin_link: Some(signin_link),
        address,
        served: Some(served),
        keys,
        fixture_link_calls,
        _root: root,
    })
}

impl MachineLinkFixture {
    pub fn keys(&self) -> &signed::SignInKeys {
        &self.keys
    }

    pub fn root_path(&self) -> &std::path::Path {
        self._root.path()
    }

    /// Holds the next due alarm before the engine samples time and applies its work.
    pub async fn hold_next_alarm(&self) -> Result<fleet_runtime::HeldPause> {
        Ok(self
            .host
            .central(&self.organization_id)
            .await?
            .runtime()
            .pause_points()
            .hold_engine(fleet_runtime::PausePoint::BeforeDriveGuard, "driver"))
    }

    /// Holds the next live renewal before Central checks the replacement token's time.
    pub async fn hold_next_machine_renewal(&self) -> Result<fleet_runtime::HeldPause> {
        Ok(self
            .host
            .central(&self.organization_id)
            .await?
            .runtime()
            .pause_points()
            .hold_central(fleet_runtime::PausePoint::BeforeRenewalApplyingSample))
    }

    /// Reads the owning engine's typed health through the fixture control.
    pub async fn engine_health(&self) -> Result<serde_json::Value> {
        let runtime = self.host.central(&self.organization_id).await?;
        Ok(collaboration_central_core::fixture_engine_admin(
            &runtime,
            collaboration_central_core::EngineAdminControl::Health {},
        )
        .await?)
    }

    /// HTTP origin of the loopback listener.
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn url(&self, organization: &str) -> String {
        format!("{}/v1/organizations/{organization}/link", self.origin())
    }

    /// Ask the live organization for a grant and sign a fresh fixture bearer.
    pub async fn mint_machine_token(&self) -> Result<String> {
        mint_enrolled_machine_token(
            &self.host,
            &self.organization_id,
            &self.enrollment_id,
            self.clock.utc_now().timestamp(),
        )
        .await
    }

    pub fn client(&self) -> Result<reqwest::Client> {
        Ok(reqwest::Client::builder().no_proxy().build()?)
    }

    pub fn token_for_installation(&self, machine_id: &str) -> Result<String> {
        let encoded = self.token.split('.').nth(1).ok_or("fixture token claims")?;
        let mut claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded)?)?;
        signed::set_claim(
            claims
                .get_mut("principal")
                .ok_or("fixture machine principal")?,
            "machine_id",
            json!(machine_id),
        )?;
        signed::sign(
            &json!({"alg":"EdDSA","typ":"at+jwt","kid":"stamp-a"}),
            &claims,
            7,
        )
    }

    pub async fn connect(&self) -> Result<WebSocket> {
        Ok(self
            .client()?
            .get(self.url(signed::ORGANIZATION))
            .bearer_auth(&self.token)
            .header(
                central_link_protocol::MAC_VOCABULARY_HEADER,
                central_link_protocol::MacVocabulary::CURRENT.header_value(),
            )
            .upgrade()
            .send()
            .await?
            .into_websocket()
            .await?)
    }

    /// Stops serving the machine link, as an outage would: live sockets close and dials are
    /// refused, while the stores and their contents stay open for [`Self::resume_link`].
    pub async fn interrupt_link(&mut self) -> Result<()> {
        match self.served.take() {
            Some(served) => served.stop().await,
            None => Err("the machine link is already interrupted".into()),
        }
    }

    /// Serves the machine link again at the same address, over the same stores.
    pub async fn resume_link(&mut self) -> Result<()> {
        if self.served.is_some() {
            return Err("the machine link is already served".into());
        }
        let listener = tokio::net::TcpListener::bind(self.address).await?;
        self.served = Some(ServedLink::serve(self.host.clone(), listener));
        Ok(())
    }

    /// Stops serving both links and closes every store, leaving the files under
    /// [`Self::root_path`] for another process to own. [`Self::restart_host`]
    /// opens them here again.
    pub async fn release_stores(&mut self) -> Result<()> {
        if let Some(served) = self.served.take() {
            served.stop().await?;
        }
        if let Some(signin) = self.signin_link.take() {
            signin.shutdown().await?;
        }
        self.host.close().await;
        Ok(())
    }

    /// Reopens Central over the same SQLite files without binding either listener.
    async fn reopen_host(&mut self) -> Result<()> {
        if let Some(served) = self.served.take() {
            served.stop().await?;
        }
        if let Some(signin) = self.signin_link.take() {
            signin.shutdown().await?;
        }
        self.host.close().await;
        self.host = open_host(
            self._root.path(),
            self.clock.clone(),
            &self.keys,
            self.fixture_link_calls,
        )
        .await?;
        Ok(())
    }

    async fn start_listeners(&mut self, bind_address: std::net::SocketAddr) -> Result<()> {
        let listener = tokio::net::TcpListener::bind(bind_address).await?;
        self.address = listener.local_addr()?;
        self.signin_link = Some(OrganizationSignInLink::start(
            self.host.clone(),
            &self.signin_socket,
        )?);
        self.served = Some(ServedLink::serve(self.host.clone(), listener));
        Ok(())
    }

    /// Restarts Central from disk, as a process restart would: the machine link and the private
    /// sign-in listener stop, the host closes its runtime and every store, and a new host opens
    /// over the same SQLite files and serves the link again at the same address. Nothing held
    /// in the old host's memory survives.
    pub async fn restart_host(&mut self) -> Result<()> {
        self.reopen_host().await?;
        self.start_listeners(self.address).await
    }

    /// Restarts Central from disk on a fresh loopback port (`127.0.0.1:0`), updating
    /// [`Self::origin`] and [`Self::url`] to the bound address. Used when stores were released
    /// earlier and another test running alongside may have taken the old port in the meantime.
    pub async fn restart_host_at_a_free_port(&mut self) -> Result<()> {
        self.reopen_host().await?;
        self.start_listeners(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
    }

    pub async fn close(mut self) -> Result<()> {
        let serving = match self.served.take() {
            Some(served) => served.stop().await,
            None => Ok(()),
        };
        let signin = match self.signin_link.take() {
            Some(signin) => signin.shutdown().await,
            None => Ok(()),
        };
        self.host.close().await;
        let keys = self.keys.shutdown().await;
        serving?;
        signin?;
        keys
    }
}

/// The machine link while it is served: its sockets, its listener's task and that task's stop.
struct ServedLink {
    link: WorkspaceLink,
    stop: CancellationToken,
    serving: JoinHandle<std::io::Result<()>>,
}

impl ServedLink {
    fn serve(host: Arc<TokioWorkspaceHost>, listener: tokio::net::TcpListener) -> Self {
        let link = WorkspaceLink::new(host);
        let router = link.router();
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let serving = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(stopped.cancelled_owned())
                .await
        });
        Self {
            link,
            stop,
            serving,
        }
    }

    async fn stop(self) -> Result<()> {
        self.link.begin_shutdown();
        self.stop.cancel();
        let serving = self.serving.await;
        self.link.shutdown().await;
        Ok(serving??)
    }
}

async fn mint_enrolled_machine_token(
    host: &TokioWorkspaceHost,
    organization_id: &OrganizationId,
    enrollment_id: &EnrollmentId,
    now_seconds: i64,
) -> Result<String> {
    let runtime = host.central(organization_id).await?;
    let grant = runtime.decide_machine_token(&serde_json::from_value(json!({
        "organizationId": organization_id, "enrollmentId": enrollment_id, "clientId": enrollment_id,
    }))?).await?;
    let MachineTokenDecision::Grant {
        grant_expires_at, ..
    } = grant
    else {
        return Err("real machine token grant refused".into());
    };
    signed::machine_token(
        organization_id.as_str(),
        MACHINE_LINK_FIXTURE_MACHINE,
        enrollment_id.as_str(),
        now_seconds,
        grant_expires_at.0,
    )
}
