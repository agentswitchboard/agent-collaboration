//! One subscriber's link to Central for the ticket authority feed: a Router's machine link or a
//! daemon's person link. Every feed frame read goes through the shared receiver a Router and a
//! daemon run (`fleet_signin::ticket_authority`); every other frame is kept, in order, for the
//! call waiting on it.

use super::super::read;
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::{
    IssueMachineCapabilityTicket, IssueMachineCapabilityTicketResult,
    IssueMachineCapabilityTicketRpc,
};
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, SubscribeTicketAuthority, TicketAuthorityFeedFrame, TicketAuthorityRefusal,
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, FrameDirection, LinkFrame, TypedCallResult,
    decode_text, encode_text,
};
use fleet_rpc::Envelope;
use fleet_signin::ticket_authority::{FeedReception, TicketAuthorityFeed};
use futures_util::SinkExt;
use reqwest_websocket::{Message, WebSocket};
use std::collections::{BTreeMap, VecDeque};
use workspace_ids::{MachineId, TicketAuthoritySyncId};

/// How a subscription ended its opening.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Subscription {
    Ready(TicketAuthoritySyncId),
    Refused(TicketAuthorityRefusal),
}

pub(super) struct FeedSocket {
    socket: WebSocket,
    feeds: BTreeMap<TicketAuthoritySyncId, TicketAuthorityFeed>,
    pushes: BTreeMap<TicketAuthoritySyncId, VecDeque<AuthorityDelta>>,
    refused: BTreeMap<TicketAuthoritySyncId, TicketAuthorityRefusal>,
    others: VecDeque<LinkFrame>,
    closed: Option<u16>,
}

impl FeedSocket {
    pub(super) fn new(socket: WebSocket) -> Self {
        Self {
            socket,
            feeds: BTreeMap::new(),
            pushes: BTreeMap::new(),
            refused: BTreeMap::new(),
            others: VecDeque::new(),
            closed: None,
        }
    }

    pub(super) fn feed(&self, sync_id: &TicketAuthoritySyncId) -> Result<&TicketAuthorityFeed> {
        self.feeds
            .get(sync_id)
            .ok_or_else(|| format!("no feed opened as {sync_id}").into())
    }

    pub(super) async fn expect_platform_pong(&mut self) -> Result<()> {
        super::super::expect_pong(&mut self.socket).await
    }

    /// Reads one frame and routes it: a feed frame to its receiver, anything else to `others`.
    async fn pump(&mut self, expected: &'static str) -> Result<()> {
        if let Some(code) = self.closed {
            return Err(format!("{expected}: the link closed with {code}").into());
        }
        let text = match read(&mut self.socket, expected).await? {
            Message::Text(text) => text,
            Message::Close { code, .. } => {
                let code = u16::from(code);
                self.closed = Some(code);
                for feed in self.feeds.values_mut() {
                    feed.link_lost();
                }
                return Err(format!("{expected}: the link closed with {code}").into());
            }
            other => return Err(format!("{expected}: unexpected message {other:?}").into()),
        };
        if text == "pong" {
            return Ok(());
        }
        let LinkFrame::Data(frame) = decode_text(&text, FrameDirection::ToRouter)? else {
            return Ok(());
        };
        let frame = match frame.into_ticket_authority_frame() {
            Ok(frame) => frame,
            Err(other) => {
                self.others.push_back(LinkFrame::Data(*other));
                return Ok(());
            }
        };
        let sync_id = frame.sync_id().clone();
        let delta = match &frame {
            TicketAuthorityFeedFrame::Push(push) => Some(push.delta.clone()),
            TicketAuthorityFeedFrame::Refused(_)
            | TicketAuthorityFeedFrame::SyncChunk(_)
            | TicketAuthorityFeedFrame::Ready(_) => None,
        };
        let feed = self
            .feeds
            .get_mut(&sync_id)
            .ok_or_else(|| format!("{expected}: a frame for an unknown session {sync_id}"))?;
        match feed.receive(frame) {
            FeedReception::Applied { .. } => {}
            FeedReception::Refused(reason) => {
                self.refused.insert(sync_id.clone(), reason);
            }
            reception @ (FeedReception::Stale | FeedReception::Resync(_)) => {
                return Err(
                    format!("{expected}: the receiver did not apply it: {reception:?}").into(),
                );
            }
        }
        if let Some(delta) = delta {
            self.pushes.entry(sync_id).or_default().push_back(delta);
        }
        Ok(())
    }

    async fn send(&mut self, frame: &LinkFrame) -> Result<()> {
        let text = encode_text(frame, FrameDirection::ToCentral)?;
        self.socket.send(Message::Text(text)).await?;
        Ok(())
    }

    /// Opens a sync session for `target` and reads until it is ready or refused.
    pub(super) async fn subscribe(&mut self, target: &MachineId) -> Result<Subscription> {
        let sync_id: TicketAuthoritySyncId =
            super::super::super::fresh_request_id(super::super::super::NOW_SECONDS)?.parse()?;
        self.feeds
            .entry(sync_id.clone())
            .or_default()
            .begin(sync_id.clone());
        self.send(&LinkFrame::Data(DataFrame::SubscribeTicketAuthority(
            SubscribeTicketAuthority {
                sync_id: sync_id.clone(),
                target_machine_id: target.clone(),
            },
        )))
        .await?;
        loop {
            if let Some(reason) = self.refused.remove(&sync_id) {
                return Ok(Subscription::Refused(reason));
            }
            if self.feed(&sync_id)?.ready_table().is_some() {
                return Ok(Subscription::Ready(sync_id));
            }
            self.pump("ticket authority sync").await?;
        }
    }

    /// The next change the session applied, in the order Central committed it.
    pub(super) async fn next_push(
        &mut self,
        sync_id: &TicketAuthoritySyncId,
    ) -> Result<AuthorityDelta> {
        loop {
            if let Some(delta) = self.pushes.get_mut(sync_id).and_then(VecDeque::pop_front) {
                return Ok(delta);
            }
            self.pump("ticket authority push").await?;
        }
    }

    /// Asks Central for a ticket on this person link; feed frames read meanwhile are applied.
    pub(super) async fn issue(
        &mut self,
        organization: &str,
        correlation: &CorrelationId,
        request: IssueMachineCapabilityTicket,
    ) -> Result<IssueMachineCapabilityTicketResult> {
        self.send(&LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(IssueMachineCapabilityTicketRpc::request(Envelope {
                target: organization.to_owned().try_into()?,
                body: request,
            })),
        }))
        .await?;
        loop {
            let position = self.others.iter().position(|frame| {
                matches!(frame, LinkFrame::Data(DataFrame::CentralCallReply { correlation_id, .. })
                    if correlation_id == correlation)
            });
            if let Some(LinkFrame::Data(DataFrame::CentralCallReply { result, .. })) =
                position.and_then(|index| self.others.remove(index))
            {
                let TypedCallResult::Answered { reply } = *result else {
                    return Err(format!("ticket issuance was not answered: {result:?}").into());
                };
                return Ok(IssueMachineCapabilityTicketRpc::take_reply(reply)
                    .ok_or("the answer is not a ticket issuance")?
                    .body);
            }
            self.pump("ticket issuance answer").await?;
        }
    }

    /// Reads until Central closes the link, and returns its close code.
    pub(super) async fn closed(&mut self) -> Result<u16> {
        loop {
            if let Some(code) = self.closed {
                return Ok(code);
            }
            if let Err(error) = self.pump("link close").await {
                return self.closed.ok_or(error);
            }
        }
    }
}

pub(super) fn ready(subscription: Subscription) -> Result<TicketAuthoritySyncId> {
    match subscription {
        Subscription::Ready(sync_id) => Ok(sync_id),
        Subscription::Refused(reason) => {
            Err(format!("the subscription was refused: {reason:?}").into())
        }
    }
}

pub(super) fn expect_refused(subscription: Subscription, label: &str) -> Result<()> {
    if subscription != Subscription::Refused(TicketAuthorityRefusal::NotPermitted {}) {
        return Err(format!("{label}: expected NotPermitted, got {subscription:?}").into());
    }
    Ok(())
}
