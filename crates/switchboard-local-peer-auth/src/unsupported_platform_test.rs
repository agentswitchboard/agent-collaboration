#[test]
fn unsupported_platform_fails_closed() {
    use super::{PeerAuthError::UnsupportedPlatform, current_user_home};
    assert!(matches!(current_user_home(), Err(UnsupportedPlatform)));
}

#[test]
fn an_unsupported_platform_names_no_caller() {
    use super::{CallerUnknown, LoopbackConnection, ProgramRun, ancestry, program_holding};
    let loopback = "127.0.0.1:1".parse().expect("address");
    let connection = LoopbackConnection {
        caller: loopback,
        listener: loopback,
    };
    let unsupported = CallerUnknown::UnsupportedPlatform;
    assert_eq!(program_holding(&connection), Err(unsupported));
    assert_eq!(ancestry(ProgramRun {}), Err(unsupported));
}
