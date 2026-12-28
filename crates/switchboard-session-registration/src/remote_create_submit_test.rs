use super::*;

/// The wire has one word for "unknown program" and "not ready there". The asking side knows
/// which program it asked for.
#[test]
fn a_program_that_the_other_mac_cannot_start_is_named_with_where_to_look() {
    for (id, program) in [("cursor-local", "Cursor"), ("codex-local", "Codex")] {
        let endpoint = EndpointRef {
            service_id: UuidIdentity::try_from("019c0000-0000-7000-8000-000000000901".to_owned())
                .expect("service id"),
            endpoint_id: EndpointId::try_from(id.to_owned()).expect("endpoint id"),
        };
        let failure = map_remote_refusal(
            CreateRemoteSessionRefusal::UnsupportedProgram {},
            program,
            OperationId::generate(),
            endpoint,
        );
        assert_eq!(failure.effect, ProviderOperationEffect::None);
        let message = String::from(failure.message);
        assert!(
            message.starts_with(&format!("{program} is not ready on that Mac: ")),
            "{message}"
        );
        assert!(message.contains("`codex-router doctor`"), "{message}");
    }
}
