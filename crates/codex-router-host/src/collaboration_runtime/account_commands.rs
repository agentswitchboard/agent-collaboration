//! Match a Claude advertisement with its durable pin and workspace after create.
use super::{
    AccountLink, Arc, CancellationToken, HarnessAccountsRuntime, Kind, ProviderRegistrationState,
    ProviderSessionEventHub, SessionCommandListObserver, SessionPinStorePort, SessionRef, Weak, io,
};
use std::collections::VecDeque;
use tokio::sync::mpsc;

enum Update {
    List(String, Vec<String>),
    Settled(String),
}
struct Commands(mpsc::UnboundedSender<Update>);
impl SessionCommandListObserver for Commands {
    fn commands_observed(&self, session: &message_board::SessionRef, names: &[String]) {
        if session.endpoint.endpoint_id.as_str() == Kind::Claude.canonical_endpoint_id() {
            let _ = self.0.send(Update::List(
                session.session_id.as_str().to_owned(),
                names.to_vec(),
            ));
        }
    }
}

#[derive(Default)]
struct Unplaced(VecDeque<(String, Vec<String>)>);
impl Unplaced {
    fn take(&mut self, id: &str) -> Option<Vec<String>> {
        let index = self.0.iter().position(|(session, _)| session == id)?;
        self.0.remove(index).map(|(_, names)| names)
    }
    fn retain_latest(&mut self, id: String, names: Vec<String>) {
        self.take(&id);
        if self.0.len() >= 64 {
            self.0.pop_front();
        }
        self.0.push_back((id, names));
    }
}

async fn placement(
    runtime: &HarnessAccountsRuntime,
    id: &str,
) -> Option<(
    switchboard_account_contracts::AccountProfileId,
    workspace_ids::WorkspaceId,
)> {
    let pins = &runtime.pins;
    let address = SessionRef {
        machine_id: pins.machine.clone(),
        session_id: id.parse().ok()?,
    };
    let target = pins.target(&address).await.ok()?;
    if String::from(target.endpoint.endpoint_id.clone()) != Kind::Claude.canonical_endpoint_id() {
        return None;
    }
    let profile = pins.pinned_profile(&address).await.ok()??;
    let Some(ProviderRegistrationState::Registered { attachment, .. }) = pins
        .store
        .lock()
        .await
        .provider_registration_state(&target)
        .await
        .ok()?
    else {
        return None;
    };
    (attachment.machine_id == pins.machine).then_some((profile, attachment.workspace_id))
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
        while let Some(event) = tokio::select! {
            biased;
            () = stop.cancelled() => None,
            event = rx.recv() => event,
        } {
            let (id, names, settled) = match event {
                Update::List(id, names) => {
                    pending.take(&id);
                    (id, names, false)
                }
                Update::Settled(id) => {
                    let Some(names) = pending.take(&id) else {
                        continue;
                    };
                    (id, names, true)
                }
            };
            if let Some((profile, workspace)) = placement(&runtime, &id).await {
                let Some(link) = link.upgrade() else { break };
                link.commands(profile, workspace, names);
            } else if !settled {
                pending.retain_latest(id, names);
                #[cfg(feature = "runtime-test-support")]
                if let Some(gate) = runtime.wait_for_unplaced_commands.get() {
                    gate.notify_one();
                }
            }
        }
        Ok(())
    });
    Ok(())
}
#[cfg(test)]
#[path = "account_commands_test.rs"]
mod tests;
