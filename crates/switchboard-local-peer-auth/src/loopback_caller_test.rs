use super::{CallerUnknown, LoopbackConnection, program_holding};

#[test]
fn a_connection_with_another_device_is_not_looked_up() {
    let loopback = "127.0.0.1:1".parse().expect("address");
    let elsewhere = "192.0.2.1:1".parse().expect("address");
    for (caller, listener) in [(elsewhere, loopback), (loopback, elsewhere)] {
        let connection = LoopbackConnection { caller, listener };
        assert_eq!(
            program_holding(&connection),
            Err(CallerUnknown::NotLoopback)
        );
    }
}
