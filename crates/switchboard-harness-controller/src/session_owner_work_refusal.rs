use super::{
    DispatchAuthorization, DispatchResult, OwnerEvent, RefusedWorkMove, TakeBackRefusal,
    WorkOfferRefusal, definitely_unsent, take_back_work,
};
pub fn settle_refused_offer(
    authorization: DispatchAuthorization,
    refusal: WorkOfferRefusal,
    take_back: impl FnOnce(&DispatchAuthorization) -> Result<DispatchResult, TakeBackRefusal>,
) -> OwnerEvent {
    if refusal.valid_moves().contains(&RefusedWorkMove::TakeBack) {
        OwnerEvent::Dispatch(take_back_work(authorization, take_back))
    } else {
        definitely_unsent(authorization)
    }
}
