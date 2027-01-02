use super::*;

#[test]
fn missed_fire_grace_caps_at_two_minutes_and_quarter_cadence() {
    assert_eq!(SCHEDULE_MISSED_WARM_GRACE, Duration::from_secs(30));
    assert_eq!(
        missed_fire_grace(Duration::from_secs(55 * 60)),
        Duration::from_secs(120)
    );
    assert_eq!(
        missed_fire_grace(Duration::from_secs(25 * 60)),
        Duration::from_secs(120)
    );
    assert_eq!(
        missed_fire_grace(Duration::from_secs(4 * 60)),
        Duration::from_secs(60)
    );
}
