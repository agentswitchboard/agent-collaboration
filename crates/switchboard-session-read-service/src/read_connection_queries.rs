use super::{
    AdmittedAuthority, ReadConnection, UnavailableReason, VerifiedReadPrincipal, authorized_ending,
    failed_store_read, ok, unavailable_reason,
};
use crate::{
    approval_history::WaitsCut, read_authorization::authorize_search, search_reader::wire_hits,
};
use switchboard_session_calls::{
    MachineReadEnding, SearchRequest, SearchResponse, SearchSelector, WaitingApprovalsRequest,
    WaitingApprovalsResponse,
};
impl ReadConnection {
    pub(super) async fn waiting_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
        admitted_under: &AdmittedAuthority,
    ) -> WaitingApprovalsResponse {
        let address = &request.address;
        let admitted = match self
            .core
            .admit(
                principal,
                address,
                request.read_version,
                request.side_lease_id.as_ref(),
                admitted_under,
            )
            .await
        {
            Ok(admitted) => admitted,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        let mut found = match self.continue_pin(principal, address, &admitted, &request.pin_id) {
            Ok(found) => found,
            Err(ended) => return self.core.ending_reply(ended).await,
        };
        found.position =
            self.visible_position(principal, &admitted, request.read_version, found.position);
        let cut = WaitsCut {
            pin_id: &found.pin_id,
            history_id: &found.position.history_id,
            wire_history: &admitted.wire_history,
            as_of: found.position.cut.event_number,
        };
        let read = cut
            .read(&self.core.writer, principal, self.core.disclosure.as_ref())
            .await;
        match read {
            Ok(body) => {
                self.release(&admitted, ok(address, &found.position, body))
                    .await
            }
            Err(error) => {
                self.release(
                    &admitted,
                    authorized_ending(failed_store_read(address, error)),
                )
                .await
            }
        }
    }

    pub(super) async fn search_now(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
        admitted_under: &AdmittedAuthority,
    ) -> SearchResponse {
        let refused = SearchResponse::Ending {
            ending: MachineReadEnding::Refused,
        };
        if !request.read_version.is_served() || request.machine_id != self.core.machine_id {
            return refused;
        }
        if !self.core.readiness.is_ready() {
            return self.search_unavailable(UnavailableReason::Recovering);
        }
        let Some(mut authority) = authorize_search(principal, &self.core.gate) else {
            return refused;
        };
        authority.digest.side_lease = request.side_lease_id.clone();
        let _first_admission = admitted_under.set(authority.fence.clone());
        let now = self.core.now();
        let limits = &self.core.limits;
        let body = match request.selector {
            SearchSelector::Words { words } => {
                let fetch =
                    u32::try_from(limits.search_hit_cap.saturating_add(1)).unwrap_or(u32::MAX);
                let logged = match self
                    .core
                    .writer
                    .search(words.as_str(), &authority.scope, fetch)
                    .await
                {
                    Ok(logged) => logged,
                    Err(error) => return self.search_unavailable(unavailable_reason(error)),
                };
                let hits = wire_hits(
                    logged,
                    &self.core.machine_id,
                    self.core.directory.as_ref(),
                    principal.person_id(),
                    request.side_lease_id.as_ref(),
                    self.core.clock.clone(),
                )
                .await;
                let Some(result_id) = self.mint::<workspace_ids::SearchResultId>() else {
                    return refused;
                };
                self.core.searches.keep(
                    result_id.clone(),
                    authority.digest.clone(),
                    hits,
                    now,
                    limits,
                );
                self.core.searches.page(
                    &result_id,
                    &authority.digest,
                    0,
                    request.limit.get(),
                    now,
                    limits,
                )
            }
            SearchSelector::Next {
                result_id,
                from_hit,
            } => self.core.searches.page(
                &result_id,
                &authority.digest,
                from_hit,
                request.limit.get(),
                now,
                limits,
            ),
        };
        let Ok(body) = body else {
            return refused;
        };
        if request.side_lease_id.is_some() {
            for hit in &body.hits {
                let Some(entry) = self.core.directory.history(&hit.address.session_id).await else {
                    return refused;
                };
                if self
                    .core
                    .directory
                    .side_access(
                        &entry,
                        principal.person_id(),
                        request.side_lease_id.as_ref(),
                        self.core.clock.clone(),
                        false,
                    )
                    .await
                    .is_none()
                {
                    return refused;
                }
            }
        }
        self.core
            .gate
            .release(&authority.fence, SearchResponse::Ok { body })
            .await
            .unwrap_or(refused)
    }

    fn search_unavailable(&self, reason: UnavailableReason) -> SearchResponse {
        SearchResponse::Ending {
            ending: MachineReadEnding::Unavailable {
                machine_id: self.core.machine_id.clone(),
                reason,
            },
        }
    }
}
