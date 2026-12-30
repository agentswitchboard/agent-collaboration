use super::{
    CallFailure, ClockInstant, EnqueueApprovalError, FreshCorrelationId, MacCall, MacCallAddress,
    MacCallSender, PendingMacCall,
};

impl MacCallSender {
    pub(crate) fn enqueue_schedule(
        &self,
        correlation: FreshCorrelationId,
        deadline: ClockInstant,
        request: MacCall,
        address: MacCallAddress,
    ) -> Result<PendingMacCall, fleet_rpc::ScheduleCallFailure> {
        self.calls
            .state()
            .delivery
            .check_request(&request)
            .map_err(|_| CallFailure::NeverReached)?;
        self.enqueue_on_socket(correlation, deadline, request, address, None)
            .map_err(|failure| match failure {
                EnqueueApprovalError::CapacityFull => fleet_rpc::ScheduleCallFailure::CentralBusy,
                EnqueueApprovalError::Failed(error) => error.into(),
            })
    }
}
