use super::*;

#[test]
fn release_between_registration_and_first_poll_is_retained_until_write() {
    let slot = Arc::new(TurnRelease::default());
    let turn = Mutex::new(());
    let reply = ReplyTurns::default();
    let mut holder = slot.held(turn.lock().unwrap());
    holder.before_reply(&reply);
    let Err(waiting) = slot.try_take(|| turn.try_lock().ok()) else {
        panic!("contended turn acquired")
    };
    drop(holder);
    assert!(turn.try_lock().is_ok());
    assert!(!waiting.0.has_changed().unwrap());
    let Err(second) = slot.try_take(|| turn.try_lock().ok()) else {
        panic!("a second pass overtook the reply")
    };
    drop(reply);
    assert!(second.0.has_changed().is_err());
    assert!(slot.try_take(|| turn.try_lock().ok()).is_ok());
    assert!(waiting.0.has_changed().is_err());
}
