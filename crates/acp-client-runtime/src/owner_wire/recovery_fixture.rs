//! Seed real prompt slots and inspect the ordered writer without a provider process.
use super::{
    AcpFrame, DispatchAuthorization, DispatchResult, InputId, NonZeroUsize, OwnerAcpOutput,
    OwnerAcpWire, ResponseKind, TransportRefusal, TurnId,
};
use std::sync::Arc;
use switchboard_harness_contracts::{ReservedWorkReply, WorkOfferRefusal};
use tokio::sync::mpsc::error::TryRecvError;

pub struct PromptWriter(OwnerAcpOutput);

pub fn recovery_wire(behavior: Arc<dyn crate::ProviderBehavior>) -> (OwnerAcpWire, PromptWriter) {
    let (wire, output) = OwnerAcpWire::new(NonZeroUsize::MIN, behavior);
    (wire, PromptWriter(output))
}

impl PromptWriter {
    pub fn try_recv(&mut self) -> Result<Option<InputId>, TryRecvError> {
        let AcpFrame::Request {
            correlation: ResponseKind::Prompt { authorization, .. },
            ..
        } = self.0.output.try_recv()?.frame
        else {
            return Ok(None);
        };
        Ok(Some(authorization.input_id))
    }
}

pub fn offer_prompt(
    wire: &OwnerAcpWire,
    authorization: DispatchAuthorization,
    turn: TurnId,
    session: String,
    reply: ReservedWorkReply,
) -> Result<(), WorkOfferRefusal> {
    wire.offer_work_prompt(authorization, turn, session, Vec::new(), false, reply)
}

pub fn take_prompt(
    wire: &OwnerAcpWire,
    authorization: &DispatchAuthorization,
) -> Result<DispatchResult, TransportRefusal> {
    wire.take(authorization)
}
