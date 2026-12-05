use super::LinkRefusal;

#[test]
fn an_unadmitted_session_has_its_own_wire_code_apart_from_central_unavailable() {
    // Arrange
    let wire = r#"{"kind":"sessionNotAdmitted"}"#;

    // Act
    let encoded = serde_json::to_string(&LinkRefusal::SessionNotAdmitted).unwrap();
    let decoded: LinkRefusal = serde_json::from_str(wire).unwrap();

    // Assert
    assert_eq!(encoded, wire);
    assert_eq!(decoded, LinkRefusal::SessionNotAdmitted);
    assert_ne!(
        serde_json::to_string(&LinkRefusal::CentralUnavailable).unwrap(),
        wire
    );
}
