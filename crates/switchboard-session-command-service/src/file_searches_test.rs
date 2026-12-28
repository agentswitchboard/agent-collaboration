use super::*;
#[test]
fn only_a_new_search_by_the_same_person_in_the_same_session_replaces_work() {
    let searches = FileSearches::default();
    let person: workspace_ids::PersonId = "019abcde-f001-7a23-8b45-6789abcdef31".parse().unwrap();
    let key = (
        switchboard_session_log::SessionLogKey::new("a"),
        person.clone(),
    );
    let first = searches.start(key.clone());
    let other = searches.start((switchboard_session_log::SessionLogKey::new("b"), person));
    let second = searches.start(key.clone());
    assert!(first.cancelled.load(Ordering::Acquire));
    drop(first);
    assert!(!second.cancelled.load(Ordering::Acquire));
    let _latest = searches.start(key);
    assert!(second.cancelled.load(Ordering::Acquire));
    assert!(!other.cancelled.load(Ordering::Acquire));
}
