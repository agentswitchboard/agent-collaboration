use super::*;
#[test]
fn retains_one_latest_list_per_session_and_evicts_the_oldest() {
    let mut pending = Unplaced::default();
    for n in 0..64 {
        pending.retain_latest(n.to_string(), vec!["old".into()]);
    }
    pending.retain_latest("0".into(), vec!["latest".into()]);
    pending.retain_latest("64".into(), vec![]);
    assert_eq!(pending.0.len(), 64);
    assert_eq!(pending.take("1"), None);
    assert_eq!(pending.take("0"), Some(vec!["latest".into()]));
    assert_eq!(pending.take("0"), None);
    assert_eq!(pending.take("64"), Some(vec![]));
}
