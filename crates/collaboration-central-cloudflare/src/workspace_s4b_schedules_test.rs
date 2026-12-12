#![forbid(unsafe_code)]

use super::select_schedule_socket;

#[test]
fn schedule_socket_selection_checks_capability_on_every_open_socket() {
    let open_incapable = (true, false);
    let closed_capable = (false, true);
    let open_capable = (true, true);
    let choose = |sockets: &[(bool, bool)]| {
        select_schedule_socket(sockets.iter().copied(), |s| s.0, |s| s.1)
    };

    assert_eq!(choose(&[open_incapable, open_capable]), Some(open_capable));
    assert_eq!(choose(&[closed_capable, open_capable]), Some(open_capable));
    assert_eq!(choose(&[open_incapable]), None);
    assert_eq!(choose(&[closed_capable]), None);
}
