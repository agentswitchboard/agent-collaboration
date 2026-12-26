//! Match a Claude advertisement with its durable pin and workspace after create.
use super::{
    AccountLink, Arc, CancellationToken, HarnessAccountsRuntime, Kind, ProviderRegistrationState,
    ProviderSessionEventHub, SessionCommandListObserver, SessionPinStorePort, SessionRef, Weak, io,
};
use collaboration_protocol::SessionRef as Target;
use std::{collections::BTreeMap, sync::atomic::Ordering};
use switchboard_account_contracts::AccountProfileId;
use switchboard_session_store_contracts::SavedSessionPath;
use tokio::sync::mpsc;

enum Update {
    List(Target, Vec<String>),
    RowsChanged,
    Settled(String),
}
struct Commands(mpsc::UnboundedSender<Update>);
impl SessionCommandListObserver for Commands {
    fn commands_observed(&self, session: &message_board::SessionRef, names: &[String]) {
        if session.endpoint.endpoint_id.as_str() == Kind::Claude.canonical_endpoint_id() {
            let (Ok(service_id), Ok(endpoint_id), Ok(session_id)) = (
                session.endpoint.service_id.as_str().to_owned().try_into(),
                session.endpoint.endpoint_id.as_str().to_owned().try_into(),
                session.session_id.as_str().to_owned().try_into(),
            ) else {
                return;
            };
            let target = Target {
                endpoint: collaboration_protocol::EndpointRef {
                    service_id,
                    endpoint_id,
                },
                session_id,
            };
            let _ = self.0.send(Update::List(target, names.to_vec()));
        }
    }
}

#[derive(Default)]
struct Unplaced(BTreeMap<String, (Target, Vec<String>)>);
impl Unplaced {
    fn take(&mut self, id: &str) -> Option<(Target, Vec<String>)> {
        self.0.remove(id)
    }
    fn retain_latest(&mut self, target: Target, names: Vec<String>) {
        self.0
            .insert(String::from(target.session_id.clone()), (target, names));
    }
    /// Gives the list that can be placed now, and keeps the one that still can be later.
    fn decide(
        &mut self,
        placement: Placement,
        create_settled: bool,
        target: Target,
        names: Vec<String>,
    ) -> Option<(AccountProfileId, workspace_ids::WorkspaceId, Vec<String>)> {
        match placement {
            Placement::Placed(profile, workspace) => return Some((profile, workspace, names)),
            // The create is over and left no session, so nothing will ever place this list.
            Placement::NotStored if create_settled => {}
            Placement::NotStored | Placement::Waiting => self.retain_latest(target, names),
            Placement::Discard => {}
        }
        None
    }
}

enum Placement {
    /// The store has no such session, yet or for good.
    NotStored,
    Waiting,
    Discard,
    Placed(AccountProfileId, workspace_ids::WorkspaceId),
}

async fn placement(
    pins: &crate::session_account_pin_store::ProviderSessionAccountPinStore,
    target: &Target,
) -> Placement {
    let mut store = pins.store.lock().await;
    let profile = match store.saved_session_path(target).await {
        Ok(Some(SavedSessionPath::Account(recorded))) => {
            // As unavailable as a failed read, and never another account.
            let Ok(profile) = AccountProfileId::from_uuid(recorded.as_uuid()) else {
                return Placement::Waiting;
            };
            profile
        }
        Ok(Some(SavedSessionPath::BeforeAccounts)) => return Placement::Discard,
        Ok(None) => return Placement::NotStored,
        Err(_) => return Placement::Waiting,
    };
    match store.provider_registration_state(target).await {
        Ok(Some(ProviderRegistrationState::Registered { attachment, .. }))
            if attachment.machine_id == pins.machine =>
        {
            // A registration may be withheld from the current enrollment.
            drop(store);
            let Ok(session_id) = String::from(target.session_id.clone()).parse() else {
                return Placement::Discard;
            };
            let address = SessionRef {
                machine_id: pins.machine.clone(),
                session_id,
            };
            if pins.target(&address).await.as_ref().ok() == Some(target)
                && pins.pinned_profile(&address).await == Ok(Some(profile))
            {
                Placement::Placed(profile, attachment.workspace_id)
            } else {
                Placement::Discard
            }
        }
        Ok(Some(ProviderRegistrationState::Launched { .. })) | Ok(None) | Err(_) => {
            Placement::Waiting
        }
        Ok(Some(
            ProviderRegistrationState::Legacy
            | ProviderRegistrationState::Ended { .. }
            | ProviderRegistrationState::Registered { .. },
        )) => Placement::Discard,
    }
}

pub(super) fn install_commands(
    hub: &ProviderSessionEventHub,
    runtime: Arc<HarnessAccountsRuntime>,
    link: Weak<AccountLink>,
    stop: CancellationToken,
    tasks: &mut tokio::task::JoinSet<io::Result<()>>,
) -> io::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    if !hub.install_command_list_observer(Arc::new(Commands(tx.clone()))) {
        return Err(io::Error::other("duplicate command observer"));
    }
    runtime
        .creation_settled
        .set(Box::new(move |session| {
            let _ = tx.send(Update::Settled(session.session_id.as_str().to_owned()));
        }))
        .map_err(|_| io::Error::other("duplicate create observer"))?;
    tasks.spawn(async move {
        let mut pending = Unplaced::default();
        let (mut commits,writes) = {
            let db=runtime.pins.store.lock().await;
            (db.subscribe_commits(),db.session_row_writes())
        };
        let mut last_write=writes.load(Ordering::Relaxed);
        loop {
            let event = tokio::select! {
            biased;
            () = stop.cancelled() => None,
            event = rx.recv() => event,
            changed = commits.changed(), if !pending.0.is_empty() => changed.ok().map(|()|Update::RowsChanged),
            };
            let Some(event) = event else { break };
            #[cfg(feature = "runtime-test-support")]
            let observed=matches!(&event,Update::List(..));
            let create_settled=matches!(&event,Update::Settled(_));
            let updates=match event {
                Update::List(target,names)=>{
                    pending.take(&String::from(target.session_id.clone()));
                    vec![(target,names)]
                }
                Update::Settled(id)=>pending.take(&id).into_iter().collect(),
                Update::RowsChanged=>{
                    let now=writes.load(Ordering::Relaxed);
                    if now==last_write {continue}
                    last_write=now;
                    std::mem::take(&mut pending.0).into_values().collect()
                }
            };
            for (target,names) in updates {
                let placement=placement(&runtime.pins,&target).await;
                if let Some((profile,workspace,names))=pending.decide(placement,create_settled,target,names) {
                    let Some(link)=link.upgrade() else {return Ok(())};
                    link.commands(profile,workspace,names);
                }
            }
            #[cfg(feature = "runtime-test-support")]
            if observed && let Some(gate) = runtime.wait_for_unplaced_commands.get() {
                gate.notify_one();
            }
        }
        Ok(())
    });
    Ok(())
}
#[cfg(test)]
#[path = "account_commands_test.rs"]
mod tests;
