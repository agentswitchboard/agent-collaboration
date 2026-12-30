//! Separate a contended profile from normal asynchronous provider latency.
use super::{
    AccountAdapterRegistry, AccountController, AccountProfileStorePort, AccountRouterHookPort,
    ControllerError, PoolRequest, ProbePurpose, ProfileAdminStatus, SelectionCandidate,
    SelectionError, SessionPinStorePort,
};
use futures_util::{StreamExt, future::join_all, stream::FuturesUnordered};
use std::sync::Arc;

impl<
    Store: AccountProfileStorePort,
    Pins: SessionPinStorePort,
    Hooks: AccountRouterHookPort,
    Adapters: AccountAdapterRegistry,
> AccountController<Store, Pins, Hooks, Adapters>
{
    pub(super) async fn pool(
        &self,
        request: &PoolRequest<'_>,
        purpose: ProbePurpose,
    ) -> Result<(Vec<SelectionCandidate>, bool), ControllerError> {
        if !request.authorized() {
            return Err(ControllerError::OutsideScope);
        }
        // Accounts that this call already waited for and that still cannot serve. Asked
        // again they could wait again, and two of them would keep a create here forever.
        let mut waited_for = Vec::<SelectionCandidate>::new();
        loop {
            let profiles = self.store.list_profiles(request.scope.harness).await?;
            let profiles = profiles.into_iter().filter(|profile| {
                !waited_for
                    .iter()
                    .any(|known| known.profile_id == profile.profile_id)
                    && request.allows(profile)
                    && (purpose != ProbePurpose::Create
                        || profile.admin_status != ProfileAdminStatus::Draining)
            });
            let probes = profiles.map(|profile| async move {
                let waiting = Arc::new(tokio::sync::Notify::new());
                let label = profile.label.clone();
                let required = purpose == ProbePurpose::Pinned(profile.profile_id)
                    || purpose == ProbePurpose::ClaudeUsageReport;
                let mut probe =
                    Box::pin(self.probe_candidate(profile, self.now(), waiting.clone(), purpose));
                tokio::select! {
                    biased;
                    result = &mut probe => Ok(result),
                    () = waiting.notified(), if !required => Err((probe, label)),
                }
            });

            let mut candidates = Vec::new();
            let mut waiting = FuturesUnordered::new();
            let mut labels = Vec::new();
            for probe in join_all(probes).await {
                match probe {
                    Ok(result) => {
                        let mut candidate = result?;
                        candidate.select_model_family(request.limit_id, self.now());
                        candidates.push(candidate);
                    }
                    Err((probe, label)) => {
                        waiting.push(probe);
                        labels.push(label);
                    }
                }
            }
            // A pin only needs its own probe. An incomplete pool cannot open
            // an exhaustion episode, even when every readable account is empty.
            if purpose == ProbePurpose::Create
                && !candidates
                    .iter()
                    .any(|c| request.health(c, self.now()).is_ok())
                && let Some(result) = waiting.next().await
            {
                // The owner could have changed policy or retired a profile
                // during the wait. Select again from the current store.
                match result {
                    Err(ControllerError::Selection(SelectionError::Busy(mut busy))) => {
                        busy.others = labels.into_iter().filter(|l| l != &busy.first).collect();
                        return Err(SelectionError::Busy(busy).into());
                    }
                    other => {
                        let mut candidate = other?;
                        candidate.select_model_family(request.limit_id, self.now());
                        if request.health(&candidate, self.now()).is_err() {
                            waited_for.push(candidate);
                        }
                    }
                }
                continue;
            }
            candidates.extend(waited_for);
            candidates.sort_by_key(|c| c.profile_id);
            return Ok((candidates, waiting.is_empty()));
        }
    }
}
