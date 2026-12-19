use super::*;
use crate::person_proof::{
    PASSKEY_SECOND_FACTOR_METHOD, SecondFactorMethod,
    TICKET_KEY_LIFECYCLE_FRESH_PASSKEY_WINDOW_SECONDS as WINDOW,
};
use hegel::generators as gs;
use serde_json::{Value, json};

fn attachment(factor: Value) -> PersonSocketAttachment {
    serde_json::from_value(json!({
        "connectionId":"019f0000-0000-7000-8000-00000000f002","clientType":"web",
        "personId":"019f0000-0000-7000-8000-00000000f003","sessionId":"019f0000-0000-7000-8000-00000000f004",
        "organizationId":"019f0000-0000-7000-8000-00000000f001","permissions":["workspace:joinAny"],
        "authorizationSnapshotAtMs":100000,"authorizationSnapshotValidUntilMs":400000,
        "personRevision":1,"organizationRevision":1,"sessionExpiresAtMs":500000,"secondFactor":factor
    })).unwrap()
}

#[test]
fn passkey_is_exact_and_only_the_closed_sixty_second_window_is_fresh() {
    assert_eq!(PASSKEY_SECOND_FACTOR_METHOD, "passkey");
    assert_eq!(WINDOW, 60);
    assert!(!attachment(Value::Null).has_fresh_passkey_step_up(100000, WINDOW));
    for name in [
        "passkey",
        "app",
        "totp",
        "recoveryCode",
        "backup-code",
        "Passkey",
    ] {
        let mut link = attachment(json!({"at":100,"method":name}));
        assert!(link.is_well_formed());
        for age in [-1, 0, 60000, 60001] {
            assert_eq!(
                link.has_fresh_passkey_step_up(100000 + age, WINDOW),
                name == "passkey" && (0..=60000).contains(&age)
            );
        }
        let factor = link.second_factor.as_mut().unwrap();
        factor.method = SecondFactorMethod::Other(String::new());
        assert!(!link.is_well_formed());
    }
    assert!(serde_json::from_value::<SecondFactorMethod>(json!("")).is_err());
    let mut link = attachment(json!({"at":100,"method":"passkey"}));
    assert!(!link.has_fresh_passkey_step_up(i64::MIN, WINDOW));
    link.second_factor.as_mut().unwrap().at.0 = i64::MAX;
    assert!(!link.has_fresh_passkey_step_up(0, WINDOW));
}

#[hegel::test(test_cases = 256)]
fn only_passkey_is_fresh_at_generated_ages(case: hegel::TestCase) {
    let name = match case.draw(gs::integers::<u8>().max_value(4)) {
        0 => "passkey".into(),
        1 => "app".into(),
        2 => "recoveryCode".into(),
        3 => "totp".into(),
        _ => format!("passkey{}", case.draw(gs::integers::<u32>())),
    };
    let age = case.draw(gs::integers::<i64>().min_value(-5000).max_value(70000));
    let factor = json!({"at":100,"method":name});
    let link = attachment(factor.clone());
    assert_eq!(serde_json::to_value(link.second_factor()).unwrap(), factor);
    assert_eq!(
        link.has_fresh_passkey_step_up(100000 + age, WINDOW),
        name == "passkey" && (0..=60000).contains(&age)
    );
}
