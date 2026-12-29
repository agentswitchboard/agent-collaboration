//! A managed session with one saved reply, written before the Host starts. Workspace sessions
//! share one registration across the provider store, credentials and session log.

use std::path::Path;
use std::sync::Arc;

use codex_router_secret_store::session_secret_sealer::{
    SessionSecret, SessionSecretContext, SessionSecretSealer,
};
use collaboration_protocol::{
    EndpointRef, ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef, UuidIdentity,
};
use router_clock::RuntimeClock;
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_session_events::{RecordingBudget, SESSION_LOG_FILE_NAME, SessionLogWriter};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, SessionLogSessionInput};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::{CentralSessionId, WorkspaceId};

pub(super) type SeedResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The managed endpoint the seeded session is held by.
pub(super) const SEEDED_ENDPOINT: &str = "claude-local";

/// What the seeded session's history says, so a read can be checked against it.
pub(super) const SEEDED_REPLY: &str = "the earlier exchange";

pub(super) struct SeedWorkspaceBinding {
    pub(super) credentials: CredentialsStore,
    pub(super) attachment: ProviderRegistrationAttachment,
    pub(super) sealer: SessionSecretSealer,
}

impl SeedWorkspaceBinding {
    async fn save(
        self,
        store: &mut ProviderOperationStore,
        record: &ProviderSessionRecord,
        central: &CentralSessionId,
    ) -> SeedResult<WorkspaceId> {
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Claude,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        store
            .record_provider_launch(record, &self.attachment, &launch)
            .await?;

        let target = &record.target;
        let attachment = self
            .save_credential(target, central, record.updated_at_ms)
            .await?;
        store
            .save_provider_registration(
                target,
                &attachment,
                &ProviderSessionBinding::new(central.clone()),
                record.updated_at_ms,
            )
            .await?;
        Ok(attachment.workspace_id)
    }

    pub(super) async fn seed_interactive_only(
        self,
        collaboration: &Path,
        service_id: &UuidIdentity,
        clock: &dyn RuntimeClock,
    ) -> SeedResult<SessionRef> {
        let target = SessionRef {
            endpoint: EndpointRef {
                service_id: service_id.clone(),
                endpoint_id: SEEDED_ENDPOINT.to_owned().try_into()?,
            },
            session_id: "interactive-startup-only".to_owned().try_into()?,
        };
        let central = "019f0000-0000-7000-8000-00000000da16".parse()?;
        self.save_credential(&target, &central, clock.utc_now().timestamp_millis())
            .await?;
        let mut store =
            ProviderOperationStore::open(&collaboration.join("provider-operations.sqlite")).await?;
        assert!(
            store.managed_session_ids().await?.is_empty(),
            "no provider record may contribute a startup custody notification"
        );
        Ok(target)
    }

    async fn save_credential(
        mut self,
        target: &SessionRef,
        central: &CentralSessionId,
        updated_at_ms: i64,
    ) -> SeedResult<ProviderRegistrationAttachment> {
        // Startup reopens the credential and authenticates it against this exact binding.
        let attachment = self.attachment;
        let session = String::from(target.session_id.clone());
        let context = SessionSecretContext::new(
            attachment.machine_id.as_str(),
            attachment.enrollment_id.as_str(),
            &session,
            central.as_str(),
        )?;
        let placeholder = fleet_identity_protocol::SessionSecret::from_bytes(&[0x42; 32]);
        let secret =
            SessionSecret::copy_from(placeholder.expose_secret()).ok_or("empty fixture secret")?;
        let credential = SessionCredentialWrite::new(
            central.clone(),
            attachment.machine_id.clone(),
            attachment.organization_id.as_str().to_owned(),
            attachment.enrollment_id.as_str().to_owned(),
            attachment.workspace_id.clone(),
            StoredCredentialHarness::parse("claude")?,
            String::from(target.endpoint.service_id.clone()),
            String::from(target.endpoint.endpoint_id.clone()),
            session.parse()?,
            self.sealer.seal(&context, &secret)?,
        )?;
        self.credentials
            .save_session_credential(&credential, updated_at_ms)
            .await?;
        self.credentials.close().await?;
        Ok(attachment)
    }
}

/// A finished assistant reply at `place`.
fn saved_reply(id: &str, place: u64, text: &str) -> SeedResult<Item> {
    Ok(Item {
        id: id.parse()?,
        turn: Some("turn-1".parse()?),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000)?,
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse()?,
                order: ItemOrder::from(1),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    })
}

/// Seeds `session` under the Host collaboration directory `collaboration`, whose service
/// identity is `service_id`, bound to `workspace` (none: a local-only session, which the Mac's
/// owner reads with a local owner proof alone); answers its hub address.
pub(super) async fn seed_registered_session(
    collaboration: &Path,
    service_id: &UuidIdentity,
    session: &str,
    workspace: Option<SeedWorkspaceBinding>,
    owner: ProviderIdentity,
    clock: Arc<dyn RuntimeClock>,
) -> SeedResult<SessionRef> {
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: SEEDED_ENDPOINT.to_owned().try_into()?,
        },
        session_id: session.to_owned().try_into()?,
    };
    let mut store =
        ProviderOperationStore::open(&collaboration.join("provider-operations.sqlite")).await?;
    let record = ProviderSessionRecord {
        account_profile_id: None,
        desired_state: Default::default(),
        antigravity_account_id: None,
        target: target.clone(),
        working_directory: collaboration.display().to_string().try_into()?,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: owner.clone(),
        approver: owner,
        updated_at_ms: clock.utc_now().timestamp_millis(),
        resume: Default::default(),
    };

    let (writer, task) = SessionLogWriter::open(
        &collaboration.join(SESSION_LOG_FILE_NAME),
        Arc::clone(&clock),
        RecordingBudget::default(),
    )
    .await?;
    writer.run_startup_recovery().await?;
    let central: CentralSessionId = writer.mint_event_id().as_str().parse()?;
    let workspace_id = match workspace {
        Some(binding) => Some(binding.save(&mut store, &record, &central).await?),
        None => {
            store.record_session(&record).await?;
            None
        }
    };
    drop(store);
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let key =
        SessionLogKey::for_hub_session(&String::from(service_id.clone()), SEEDED_ENDPOINT, session);
    writer
        .ensure_session(&SessionLogSessionInput {
            session_key: key.clone(),
            agent_kind: None,
            agent_session_id: None,
        })
        .await?;
    writer
        .bind_registration(&key, &central, workspace_id.as_ref())
        .await?;
    writer
        .commit_events(
            key,
            None,
            vec![writer.new_event(SessionLogEventPayload::ItemFinished {
                item: saved_reply("i1", 1, SEEDED_REPLY)?,
            })],
        )
        .await?;
    // Every commit above was awaited, so the history is saved; the Host's own writer reopens it.
    stop.cancel();
    running.await?;
    drop(writer);
    Ok(target)
}
