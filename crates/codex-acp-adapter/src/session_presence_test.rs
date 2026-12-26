use super::*;

#[test]
fn two_bindings_count_as_one_and_a_late_drop_keeps_the_replacement() {
    let presence = CodexSessionPresence::default();
    let generation = CancellationToken::new();
    let session = SessionId::try_from("lease-target".to_owned()).unwrap();
    let original = presence.claim(session.clone(), generation.clone());
    let replacement = presence.claim(session.clone(), generation);

    assert!(presence.contains(&session));
    drop(original);
    assert!(presence.contains(&session));
    drop(replacement);
    assert!(!presence.contains(&session));
}

#[test]
fn retirement_hides_a_claim_before_the_binding_drops() {
    let presence = CodexSessionPresence::default();
    let generation = CancellationToken::new();
    let frontend = generation.child_token();
    let session = SessionId::try_from("lease-target".to_owned()).unwrap();
    let lease = presence.claim(session.clone(), generation.clone());

    frontend.cancel();
    assert!(presence.contains(&session));
    generation.cancel();
    assert!(!presence.contains(&session));
    drop(lease);
}

#[test]
fn release_retires_only_existing_bindings_of_the_selected_session() {
    let presence = CodexSessionPresence::default();
    let backend = CancellationToken::new();
    let target = SessionId::try_from("close-target".to_owned()).unwrap();
    let sibling = SessionId::try_from("sibling".to_owned()).unwrap();
    let first = presence.claim(target.clone(), backend.clone());
    let other = presence.claim(sibling.clone(), backend.clone());
    let second = presence.claim(target.clone(), backend.clone());
    presence.release_session(&target);
    assert!(!presence.contains(&target));
    assert!(first.claim.is_cancelled() && second.claim.is_cancelled());
    assert!(presence.contains(&sibling));
    assert!(!other.claim.is_cancelled());
    assert!(!backend.is_cancelled());
    let replacement = presence.claim(target.clone(), backend.clone());
    drop((first, second));
    assert!(presence.contains(&target));
    backend.cancel();
    assert!(replacement.claim.is_cancelled());
}

#[test]
fn a_load_in_progress_is_released_without_publishing_an_idle_session() {
    let presence = CodexSessionPresence::default();
    let target = SessionId::try_from("load-target".to_owned()).unwrap();
    let load = presence.reserve_load(target.clone(), CancellationToken::new());
    assert!(!presence.contains(&target));
    presence.release_session(&target);
    let late = presence.claim(target.clone(), load.claim.as_ref().clone());
    assert!(late.claim.is_cancelled());
    assert!(!presence.contains(&target));
}
