//! Machine observations and session-proved status reads use separate link calls.
use crate::wake_rpc::WakeSessionCall;
use fleet_identity_protocol::{OrganizationId, SessionSecret};
use fleet_rpc::{IndependentReplyRpc, Rpc};
use serde::{Deserialize, Deserializer, Serialize};
use workspace_ids::MessageId;
use workspace_model::message_wait::{MessageStatusDetail, MessageWaitReport};

pub const MAX_WAIT_REPORTS: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportMessageWaits {
    #[schemars(length(max = 64))]
    reports: Vec<MessageWaitReport>,
}

impl ReportMessageWaits {
    #[must_use]
    pub fn new(reports: Vec<MessageWaitReport>) -> Option<Self> {
        (reports.len() <= MAX_WAIT_REPORTS).then_some(Self { reports })
    }

    #[must_use]
    pub fn reports(&self) -> &[MessageWaitReport] {
        &self.reports
    }
}

impl<'de> Deserialize<'de> for ReportMessageWaits {
    fn deserialize<D: Deserializer<'de>>(wire: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            reports: Vec<MessageWaitReport>,
        }
        let fields: Fields = crate::link_typed_calls::named_map(wire)?;
        Self::new(fields.reports)
            .ok_or_else(|| serde::de::Error::custom("more than 64 message waits"))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitsReported {}

pub struct ReportMessageWaitsRpc;

impl Rpc for ReportMessageWaitsRpc {
    type Target = OrganizationId;
    type Request = ReportMessageWaits;
    type Reply = WaitsReported;
}

impl IndependentReplyRpc for ReportMessageWaitsRpc {}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MessageStatusDetailReply {
    pub detail: Option<MessageStatusDetail>,
}

pub struct MessageStatusDetailRpc;

impl Rpc for MessageStatusDetailRpc {
    type Target = OrganizationId;
    type Request = WakeSessionCall<SessionSecret, MessageId>;
    type Reply = MessageStatusDetailReply;
}

impl IndependentReplyRpc for MessageStatusDetailRpc {}

#[cfg(test)]
#[path = "message_wait_rpc_test.rs"]
mod tests;
