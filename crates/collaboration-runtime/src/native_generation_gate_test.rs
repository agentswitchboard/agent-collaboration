use super::*;

/// A stopping server takes no new work, and the turns that run keep their connection.
#[test]
fn a_closed_gate_admits_nobody_and_leaves_the_connected_until_it_is_retired() {
    let service: collaboration_protocol::UuidIdentity = "00000000-0000-4000-8000-000000000001"
        .to_owned()
        .try_into()
        .unwrap();
    let generations = crate::CodexGenerationSequence::new(service);
    let gate = NativeGenerationGate::for_account_server();
    let open = |gate: &NativeGenerationGate| {
        gate.activate(
            generations.next_generation().unwrap(),
            "/s.sock".into(),
            None,
        )
    };
    open(&gate).unwrap();
    let connected = gate.acquire().unwrap();
    assert!(!connected.closing().is_cancelled());

    gate.for_work(()).close().unwrap();
    assert!(gate.acquire().is_err());
    assert!(connected.closing().is_cancelled());
    assert!(!connected.retirement().is_cancelled());
    assert!(open(&gate).is_err(), "its server still runs");

    gate.retire().unwrap();
    assert!(connected.retirement().is_cancelled());
    open(&gate).unwrap();
    assert!(!gate.acquire().unwrap().closing().is_cancelled());
}
