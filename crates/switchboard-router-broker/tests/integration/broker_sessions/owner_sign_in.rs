//! The owner's sign-in the broker mints through, answering without a Central.
use super::{LOCAL, ORG, PERSON};
use switchboard_router_broker::{
    broker_wire::MintRefusalReason,
    person_mint::{MintFuture, PersonMintPort},
};

pub(super) struct TestSignIn {
    pub(super) available: bool,
}
impl PersonMintPort for TestSignIn {
    fn mint_fresh<'a>(
        &'a self,
        target: &'a workspace_ids::MachineId,
        _: router_clock::ClockInstant,
    ) -> MintFuture<'a> {
        Box::pin(async move {
            if !self.available {
                return Err(MintRefusalReason::ProviderUnavailable);
            }
            Ok(central_person_link_client::GatewayUpgrade {
                bearer: zeroize::Zeroizing::new("signed.fixture.bearer".into()),
                url: format!("wss://central.example/v1/organizations/{ORG}/ws/cli"),
                organization_id: ORG.parse().unwrap(),
                person_id: PERSON.parse().unwrap(),
                target_machine_id: target.as_str().parse().unwrap(),
                jti: LOCAL.parse().unwrap(),
            })
        })
    }
}
