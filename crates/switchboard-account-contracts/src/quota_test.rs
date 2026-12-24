use super::*;
#[test]
fn decimal_balances_keep_precision_and_reject_invalid_wire_values() {
    for raw in [
        "0",
        "00.000",
        "0.25",
        "62500.0000000000000000",
        "0001",
        "99999999999999999999999999999999",
    ] {
        let balance = CreditBalance::new(raw).unwrap();
        assert_eq!(balance.as_str(), raw);
        let summary = CreditsSummary::Limited { balance };
        assert_eq!(
            summary.has_available_credits(),
            !matches!(raw, "0" | "00.000")
        );
        let wire = serde_json::json!({"kind":"limited","balance":raw});
        assert_eq!(serde_json::to_value(&summary).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<CreditsSummary>(wire).unwrap(),
            summary
        );
    }
    for raw in [
        "", "-1", "+1", ".5", "1.", "1e3", "1,000", "1.2.3", " 1", "1 ", "０",
    ] {
        assert_eq!(
            CreditBalance::new(raw),
            Err(CreditBalanceError::InvalidDecimal)
        );
        assert!(serde_json::from_value::<CreditBalance>(serde_json::json!(raw)).is_err());
    }
}
#[test]
fn explicit_summary_overrides_unlimited_even_when_depleted() {
    let mut health = ProfileQuotaHealth::default();
    assert!(!health.credits_summary().has_available_credits());
    health.credits_unlimited = Some(true);
    assert_eq!(health.credits_summary(), CreditsSummary::Unlimited);
    for summary in [
        CreditsSummary::None,
        CreditsSummary::AvailableUnknownBalance,
        CreditsSummary::Limited {
            balance: CreditBalance::new("1.5").unwrap(),
        },
    ] {
        health.credits_availability = Some(summary.clone());
        assert_eq!(health.credits_summary(), summary);
        assert_eq!(
            summary.has_available_credits(),
            summary != CreditsSummary::None
        );
    }
}
