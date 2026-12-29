//! Real device login against a Sign-in that speaks HTTP on loopback.
//!
//! The enrollment store accepts only HTTPS sign-in origins, and the production refresh adapter
//! is private to its crate. These two adapters change exactly that: one swaps the scheme at the
//! store's edge, the other posts the same refresh form over HTTP.

use super::{PreviewResult, launch_options::PreviewLaunch};
use codex_router_host::HostMessageSystemFixture;
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use reqwest::Url;
use router_clock::RuntimeClock;
use std::{path::PathBuf, sync::Arc, time::Duration};
use switchboard_central_link::{
    DialAddress,
    lease_source::LeaseSource,
    link_driver::{DriverSettings, LinkDriver},
};
use switchboard_credentials_store::{CREDENTIALS_DATABASE, load_or_create_machine_id_with_clock};
use switchboard_machine_enrollment::{
    BindingGeneration, ConditionalWrite, CredentialStore, CredentialStoreError, DeviceInstructions,
    EnrollmentBinding, EnrollmentEnd, EnrollmentFailure, EnrollmentKey, EnrollmentMetadata,
    EnrollmentRequest, KeyedEnrollment, MachineId, RefreshAnswer, RefreshCredential, RefreshSource,
    SignInClient, SignInDeployment, StoreDurability, StoredEnrollment, decode_refresh,
};
use switchboard_machine_enrollment_store::MachineEnrollmentStore;
use switchboard_message_system::{
    CentralWorkPort, MessageSystemObservation, MessageSystemStatus,
    test_support::{LinkFixture, start_with_link_fixture},
};
use tokio::sync::watch;

const TOKEN_PATH: &str = "/api/auth/oauth2/token";
const REFRESH_WAIT: Duration = Duration::from_secs(30);

/// Presents loopback bindings to the sign-in client and stores them under the HTTPS spelling of
/// the same origin.
struct LoopbackHttpsOriginAdapterStore {
    inner: MachineEnrollmentStore,
    loopback: SignInDeployment,
    stored: SignInDeployment,
}

impl LoopbackHttpsOriginAdapterStore {
    fn new(inner: MachineEnrollmentStore, loopback: SignInDeployment) -> PreviewResult<Self> {
        let port = loopback.origin().port().ok_or("sign-in needs a port")?;
        let stored = SignInDeployment::new(format!("https://127.0.0.1:{port}/").parse()?)?;
        Ok(Self {
            inner,
            loopback,
            stored,
        })
    }

    /// Any other stored origin belongs to a different deployment and is refused, not renamed.
    fn as_loopback(
        &self,
        stored: StoredEnrollment,
    ) -> Result<StoredEnrollment, CredentialStoreError> {
        let deployment = match &stored {
            StoredEnrollment::Empty => return Ok(stored),
            StoredEnrollment::Active(binding) => &binding.context.deployment,
            StoredEnrollment::Ended { deployment, .. } => deployment,
        };
        if deployment != &self.stored {
            return Err(CredentialStoreError::EnrollmentScopeMismatch);
        }
        Ok(match stored {
            StoredEnrollment::Empty => StoredEnrollment::Empty,
            StoredEnrollment::Active(mut binding) => {
                binding.context.deployment = self.loopback.clone();
                StoredEnrollment::Active(binding)
            }
            StoredEnrollment::Ended {
                generation,
                why,
                key,
                deployment: _,
            } => StoredEnrollment::Ended {
                generation,
                why,
                key,
                deployment: self.loopback.clone(),
            },
        })
    }
}

impl CredentialStore for LoopbackHttpsOriginAdapterStore {
    fn durability(&self) -> StoreDurability {
        self.inner.durability()
    }

    async fn read(&self) -> Result<StoredEnrollment, CredentialStoreError> {
        self.as_loopback(self.inner.read().await?)
    }

    async fn read_for_key(
        &self,
        requested: &EnrollmentKey,
    ) -> Result<KeyedEnrollment, CredentialStoreError> {
        match self.inner.read_for_key(requested).await? {
            KeyedEnrollment::Snapshot(stored) => {
                Ok(KeyedEnrollment::Snapshot(self.as_loopback(stored)?))
            }
            KeyedEnrollment::DifferentEnrollment => Ok(KeyedEnrollment::DifferentEnrollment),
        }
    }

    async fn read_metadata(&self) -> Result<EnrollmentMetadata, CredentialStoreError> {
        self.inner.read_metadata().await
    }

    async fn replace(
        &self,
        expected: BindingGeneration,
        binding: &EnrollmentBinding,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        if binding.context.deployment != self.loopback {
            return Err(CredentialStoreError::EnrollmentScopeMismatch);
        }
        let mut stored = binding.clone();
        stored.context.deployment = self.stored.clone();
        self.inner.replace(expected, &stored).await
    }

    async fn remove(
        &self,
        expected: BindingGeneration,
        why: EnrollmentEnd,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.inner.remove(expected, why).await
    }

    async fn mark_unusable(
        &self,
        expected: BindingGeneration,
        why: EnrollmentEnd,
    ) -> Result<ConditionalWrite, CredentialStoreError> {
        self.inner.mark_unusable(expected, why).await
    }
}

/// The production refresh exchange, over HTTP to the loopback Sign-in.
#[derive(Clone)]
struct LoopbackHttpRefreshSource {
    http: reqwest::Client,
    token_endpoint: Url,
    clock: Arc<dyn RuntimeClock>,
}

impl LoopbackHttpRefreshSource {
    fn new(sign_in_origin: &Url, clock: Arc<dyn RuntimeClock>) -> PreviewResult<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()?,
            token_endpoint: sign_in_origin.join(TOKEN_PATH)?,
            clock,
        })
    }

    fn with_clock(&self, clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            http: self.http.clone(),
            token_endpoint: self.token_endpoint.clone(),
            clock,
        }
    }

    async fn exchange(&self, credential: &RefreshCredential) -> reqwest::Result<RefreshAnswer> {
        let answer = self
            .http
            .post(self.token_endpoint.clone())
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", &credential.enrollment_id.to_string()),
                ("refresh_token", credential.refresh_token.expose_secret()),
            ])
            .send()
            .await?;
        let status = answer.status().as_u16();
        let body = zeroize::Zeroizing::new(answer.bytes().await?.to_vec());
        Ok(decode_refresh(status, None, &body))
    }
}

impl RefreshSource for LoopbackHttpRefreshSource {
    async fn refresh(&self, credential: &RefreshCredential) -> RefreshAnswer {
        let exchange =
            router_clock::timeout(self.clock.as_ref(), REFRESH_WAIT, self.exchange(credential));
        match exchange.await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) | Err(_) => RefreshAnswer::Unavailable { retry_after: None },
        }
    }
}

/// This preview Mac after its owner approved it.
pub(super) struct EnrolledMac {
    pub machine_id: MachineId,
    client: SignInClient,
    refresh: LoopbackHttpRefreshSource,
    link: DialAddress,
    custody: KeychainDataKeyCustody,
    router_root: PathBuf,
}

async fn open_mac(
    launch: &PreviewLaunch,
    custody: KeychainDataKeyCustody,
    clock: Arc<dyn RuntimeClock>,
) -> PreviewResult<(EnrolledMac, LoopbackHttpsOriginAdapterStore)> {
    let machine_id = load_or_create_machine_id_with_clock(
        &launch.router_root,
        clock.as_ref(),
        clock.utc_now().timestamp_millis(),
    )
    .await?;
    let client =
        SignInClient::new_loopback_for_test(launch.sign_in_origin.clone(), clock.clone(), |_| {})?;
    let store = LoopbackHttpsOriginAdapterStore::new(
        open_store(&launch.router_root, &custody, &machine_id, &clock).await?,
        client.deployment().clone(),
    )?;
    let mac = EnrolledMac {
        link: organization_link(launch)?,
        refresh: LoopbackHttpRefreshSource::new(&launch.sign_in_origin, clock)?,
        router_root: launch.router_root.clone(),
        machine_id,
        client,
        custody,
    };
    Ok((mac, store))
}

pub(super) async fn resume(
    launch: &PreviewLaunch,
    custody: KeychainDataKeyCustody,
    clock: Arc<dyn RuntimeClock>,
) -> PreviewResult<EnrolledMac> {
    if !launch
        .router_root
        .join(CREDENTIALS_DATABASE)
        .symlink_metadata()?
        .is_file()
    {
        return Err("resume requires a regular credentials database".into());
    }
    let (mac, store) = open_mac(launch, custody, clock).await?;
    let existing = store.read().await;
    store.inner.close().await?;
    match existing? {
        StoredEnrollment::Active(binding)
            if binding.context.machine_id == mac.machine_id
                && binding.context.organization_id == launch.organization_id =>
        {
            Ok(mac)
        }
        _ => Err("resume requires this Mac's active preview enrollment".into()),
    }
}

/// Runs the device login. `show_code` gets the code once, before the wait for the approval.
pub(super) async fn enroll(
    launch: &PreviewLaunch,
    custody: KeychainDataKeyCustody,
    clock: Arc<dyn RuntimeClock>,
    show_code: impl FnOnce(&MachineId, &DeviceInstructions) -> std::io::Result<()>,
) -> PreviewResult<EnrolledMac> {
    let (mac, store) = open_mac(launch, custody, clock).await?;
    let request = EnrollmentRequest {
        machine_id: &mac.machine_id,
        machine_label: &launch.machine_label,
        organization_id: launch.organization_id,
    };
    let enrolled = mac
        .client
        .enroll(request, &store, |instructions| {
            show_code(&mac.machine_id, instructions).map_err(|_| EnrollmentFailure::Instructions)
        })
        .await;
    store.inner.close().await?;
    enrolled?;
    Ok(mac)
}

async fn open_store(
    router_root: &std::path::Path,
    custody: &KeychainDataKeyCustody,
    machine_id: &MachineId,
    clock: &Arc<dyn RuntimeClock>,
) -> PreviewResult<MachineEnrollmentStore> {
    Ok(MachineEnrollmentStore::open(
        &router_root.join(CREDENTIALS_DATABASE),
        custody.clone(),
        machine_id.clone(),
        clock.clone(),
    )
    .await?)
}

fn organization_link(launch: &PreviewLaunch) -> PreviewResult<DialAddress> {
    let address = launch.central_link_origin.join(&format!(
        "/v1/organizations/{}/link",
        launch.organization_id
    ))?;
    DialAddress::test_loopback(address.as_str())
        .map_err(|_| "Central's link must be a loopback address".into())
}

/// The running message system, once the Host has started it.
#[derive(Clone)]
pub(super) struct LinkReadiness {
    pub status: watch::Receiver<MessageSystemObservation>,
    calls: CentralWorkPort,
}

impl LinkReadiness {
    /// Waits until Central has registered this Mac's link.
    pub async fn registered(mut self) -> PreviewResult<()> {
        drop(
            self.status
                .wait_for(|state| state.status == MessageSystemStatus::Connected)
                .await?,
        );
        self.calls
            .next_registered_link(None)
            .await
            .ok_or("Central's link closed before it registered this Mac")?
            .map_err(|refusal| format!("Central refused this Mac: {:?}", refusal.status))?;
        Ok(())
    }
}

/// Runs the production message system for this Mac, dialing Central over loopback. The Host may
/// start it again, so each start opens its own store.
pub(super) fn message_system(
    mac: &EnrolledMac,
    started: watch::Sender<Option<LinkReadiness>>,
) -> HostMessageSystemFixture {
    let (root, machine) = (mac.router_root.clone(), mac.machine_id.clone());
    let (client, refresh) = (mac.client.clone(), mac.refresh.clone());
    let (link, custody) = (mac.link.clone(), mac.custody.clone());
    let started = Arc::new(started);
    HostMessageSystemFixture::new(move |roots, clock, recipients, events| {
        let (root, machine) = (root.clone(), machine.clone());
        let client = client.clone();
        let refresh = refresh.with_clock(Arc::clone(&clock));
        let (link, custody) = (link.clone(), custody.clone());
        let started = Arc::clone(&started);
        Box::pin(async move {
            let store = match open_store(&root, &custody, &machine, &clock).await {
                Ok(store) => store,
                // The Host's seam has no failure; without a store this Mac cannot run at all.
                Err(error) => {
                    tracing::error!(%error, "the preview enrollment store could not open");
                    std::process::exit(1);
                }
            };
            let system = start_with_link_fixture(
                roots,
                machine,
                store,
                clock,
                recipients,
                events,
                LinkFixture {
                    discovery: client,
                    refresh,
                    run_driver: move |driver| drive_over_loopback(driver, link.clone()),
                },
            );
            started.send_replace(Some(LinkReadiness {
                status: system.status(),
                calls: system.central_calls(),
            }));
            system
        })
    })
}

/// Sign-in publishes an HTTPS link; the preview dials the same Central over loopback.
async fn drive_over_loopback<Source: LeaseSource<EnrollmentKey> + 'static>(
    mut driver: LinkDriver<EnrollmentKey, Source>,
    address: DialAddress,
) {
    let settings = {
        let Ok(current) = driver
            .settings
            .wait_for(|value| value.address.is_ok())
            .await
        else {
            return;
        };
        DriverSettings {
            binding: current.binding.clone(),
            address: Ok(address),
        }
    };
    let (_keep, updates) = watch::channel(settings);
    driver.settings = updates;
    Box::pin(driver.run()).await;
}

#[cfg(test)]
#[path = "loopback_enrollment_test.rs"]
mod tests;
