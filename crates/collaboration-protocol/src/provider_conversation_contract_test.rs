use super::ProviderTransport;
#[test]
fn provider_transport_local_protocol_and_stdio_acp_have_distinct_wire_names() {
    for (expected, transport) in [
        ("stdioAcp", ProviderTransport::StdioAcp),
        ("localProtocol", ProviderTransport::LocalProtocol),
    ] {
        let wire = serde_json::to_value(transport).unwrap();
        assert_eq!(wire, expected);
        assert_eq!(
            serde_json::from_value::<ProviderTransport>(wire).unwrap(),
            transport
        );
    }
}
