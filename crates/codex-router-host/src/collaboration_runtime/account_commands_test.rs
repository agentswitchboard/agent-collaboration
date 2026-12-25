use super::*;
#[test]
fn retains_one_latest_list_per_session_without_evicting_other_sessions() {
    let target = |n: usize| Target {
        endpoint: collaboration_protocol::EndpointRef {
            endpoint_id: "claude-local".to_owned().try_into().unwrap(),
            service_id: "019abcde-f001-7a23-8b45-6789abcdef20"
                .to_owned()
                .try_into()
                .unwrap(),
        },
        session_id: n.to_string().try_into().unwrap(),
    };
    let mut pending = Unplaced::default();
    for n in 0..64 {
        pending.retain_latest(target(n), vec!["old".into()]);
    }
    pending.retain_latest(target(0), vec!["latest".into()]);
    pending.retain_latest(target(64), vec![]);
    assert_eq!(pending.0.len(), 65);
    assert_eq!(pending.take("1"), Some((target(1), vec!["old".into()])));
    assert_eq!(pending.take("0"), Some((target(0), vec!["latest".into()])));
    assert_eq!(pending.take("0"), None);
    assert_eq!(pending.take("64"), Some((target(64), vec![])));
}
