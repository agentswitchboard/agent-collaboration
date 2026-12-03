use super::{OpeningInstance, OpeningOffer, ProvisionalPermissionRoutes};
use std::sync::Arc;

#[test]
fn an_identified_provisional_open_wins_over_an_unrelated_taken_open() {
    let routes = Arc::new(ProvisionalPermissionRoutes::default());
    let exact_offer = OpeningOffer::default();
    let other_offer = OpeningOffer::default();
    let exact = routes.start(&OpeningInstance::default(), &exact_offer);
    let other = routes.start(&OpeningInstance::default(), &other_offer);
    assert!(exact_offer.take());
    assert!(other_offer.take());
    assert!(
        !routes.is_provisional("known"),
        "two unnamed openings are ambiguous"
    );

    exact.identify("known".to_owned());
    assert!(routes.is_provisional("known"));
    other.identify("known".to_owned());
    assert!(
        !routes.is_provisional("known"),
        "two exact matches are ambiguous"
    );
    drop(other);
    assert!(routes.is_provisional("known"));
    assert!(!routes.is_provisional("unrelated"));
}
