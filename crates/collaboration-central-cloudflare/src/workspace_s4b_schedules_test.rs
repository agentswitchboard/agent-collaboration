#![forbid(unsafe_code)]

use super::{is_unique_capable_socket, select_schedule_socket};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Socket {
    Incapable,
    Closed,
    First,
    Second,
}

#[test]
fn schedule_socket_selection_checks_capability_on_every_open_socket() {
    use Socket::{Closed, First, Incapable, Second};

    let open = |socket: &Socket| *socket != Closed;
    let capable = |socket: &Socket| *socket != Incapable;
    for (sockets, expected) in [
        (&[Incapable, First][..], Some(First)),
        (&[First, Incapable], Some(First)),
        (&[Closed, First], Some(First)),
        (&[First, Second], None),
        (&[Second], Some(Second)),
        (&[Incapable], None),
        (&[Closed], None),
        (&[], None),
    ] {
        assert_eq!(
            select_schedule_socket(sockets.iter().copied(), open, capable),
            expected,
            "{sockets:?}"
        );
        for selected in [Incapable, Closed, First, Second] {
            assert_eq!(
                is_unique_capable_socket(
                    sockets.iter().copied(),
                    open,
                    capable,
                    |current| *current == selected
                ),
                expected == Some(selected),
                "selected {selected:?} in {sockets:?}",
            );
        }
    }
}
