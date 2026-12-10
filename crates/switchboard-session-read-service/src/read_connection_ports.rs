//! The two read ports on a reader connection: replies already released by the service, and
//! replies prepared for a server's own hand-over through the release barrier.

use std::sync::Arc;

use switchboard_session_calls::{
    FollowRequest, InspectRequest, InspectResponse, MachineReadEnding, PageRequest, PageResponse,
    SearchRequest, SearchResponse, SessionCallResponse, WaitingApprovalsRequest,
    WaitingApprovalsResponse,
};
use switchboard_session_ports::{
    GuardedReply, GuardedSessionReadPort, SessionReadPort, VerifiedReadPrincipal,
};

use super::ReadConnection;
use crate::follow_stream::ReadFollow;
use crate::gate_barrier::GateBarrier;
use crate::read_core::{AdmittedAuthority, refused};

impl ReadConnection {
    /// One unary session-targeted call under the call deadline, with the authority it was
    /// admitted under, if the caller got that far.
    async fn unary<Body>(
        &self,
        address: &workspace_ids::SessionReadAddress,
        call: impl AsyncFnOnce(&AdmittedAuthority) -> SessionCallResponse<Body>,
    ) -> (SessionCallResponse<Body>, AdmittedAuthority) {
        let admitted_under = AdmittedAuthority::new();
        let response = self
            .core
            .within_deadline(address, call(&admitted_under), &admitted_under)
            .await;
        (response, admitted_under)
    }

    async fn search_within_deadline(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
    ) -> (SearchResponse, AdmittedAuthority) {
        let admitted_under = AdmittedAuthority::new();
        let machine_id = self.core.machine_id.clone();
        let response = router_clock::timeout(
            self.core.clock.as_ref(),
            self.core.limits.call_deadline,
            self.search_now(principal, request, &admitted_under),
        )
        .await
        .unwrap_or(SearchResponse::Ending {
            ending: MachineReadEnding::CancelledOrTimedOut { machine_id },
        });
        (response, admitted_under)
    }

    /// `reply` guarded by the authority it was admitted under; a reply made before any caller
    /// was authorized says nothing about a session and is handed over as it is.
    pub(super) fn guarded<Reply>(
        &self,
        reply: Reply,
        admitted_under: AdmittedAuthority,
        refusal: Reply,
    ) -> GuardedReply<Reply> {
        match admitted_under.into_inner() {
            Some(fence) => GuardedReply::fenced(
                reply,
                Arc::new(GateBarrier::new(Arc::clone(&self.core.gate), fence)),
                refusal,
            ),
            None => GuardedReply::unfenced(reply),
        }
    }
}

fn search_refusal() -> SearchResponse {
    SearchResponse::Ending {
        ending: MachineReadEnding::Refused,
    }
}

impl SessionReadPort for ReadConnection {
    type Follow = ReadFollow;

    fn inspect(
        &self,
        principal: &VerifiedReadPrincipal,
        request: InspectRequest,
    ) -> impl Future<Output = InspectResponse> + Send {
        Box::pin(async move {
            self.inspect_guarded(principal, request)
                .await
                .into_parts()
                .0
        })
    }

    fn page(
        &self,
        principal: &VerifiedReadPrincipal,
        request: PageRequest,
    ) -> impl Future<Output = PageResponse> + Send {
        Box::pin(async move { self.page_guarded(principal, request).await.into_parts().0 })
    }

    fn follow(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FollowRequest,
    ) -> impl Future<Output = Self::Follow> + Send {
        Box::pin(self.follow_now(principal, request))
    }

    fn search(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
    ) -> impl Future<Output = SearchResponse> + Send {
        Box::pin(async move { self.search_within_deadline(principal, request).await.0 })
    }

    fn waiting_approvals(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
    ) -> impl Future<Output = WaitingApprovalsResponse> + Send {
        Box::pin(async move {
            self.waiting_approvals_guarded(principal, request)
                .await
                .into_parts()
                .0
        })
    }
}

impl GuardedSessionReadPort for ReadConnection {
    type GuardedFollow = ReadFollow;

    fn inspect_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: InspectRequest,
    ) -> impl Future<Output = GuardedReply<InspectResponse>> + Send {
        Box::pin(async move {
            let address = request.address.clone();
            let (reply, admitted_under) = self
                .unary(&address, async |admitted_under| {
                    self.inspect_now(principal, request, admitted_under).await
                })
                .await;
            self.guarded(reply, admitted_under, refused())
        })
    }

    fn page_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: PageRequest,
    ) -> impl Future<Output = GuardedReply<PageResponse>> + Send {
        Box::pin(async move {
            let address = request.address.clone();
            let (reply, admitted_under) = self
                .unary(&address, async |admitted_under| {
                    self.page_now(principal, request, admitted_under).await
                })
                .await;
            self.guarded(reply, admitted_under, refused())
        })
    }

    fn follow_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: FollowRequest,
    ) -> impl Future<Output = Self::GuardedFollow> + Send {
        Box::pin(self.follow_now(principal, request))
    }

    fn search_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SearchRequest,
    ) -> impl Future<Output = GuardedReply<SearchResponse>> + Send {
        Box::pin(async move {
            let (reply, admitted_under) = self.search_within_deadline(principal, request).await;
            self.guarded(reply, admitted_under, search_refusal())
        })
    }

    fn waiting_approvals_guarded(
        &self,
        principal: &VerifiedReadPrincipal,
        request: WaitingApprovalsRequest,
    ) -> impl Future<Output = GuardedReply<WaitingApprovalsResponse>> + Send {
        Box::pin(async move {
            let address = request.address.clone();
            let (reply, admitted_under) = self
                .unary(&address, async |admitted_under| {
                    self.waiting_now(principal, request, admitted_under).await
                })
                .await;
            self.guarded(reply, admitted_under, refused())
        })
    }
}
