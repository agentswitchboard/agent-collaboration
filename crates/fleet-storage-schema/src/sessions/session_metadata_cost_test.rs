use super::{
    CLOSED, Changed, ENROLLMENT, MACHINE, Number, PARENT, PRIMARY, REGISTERED, Statement, Text,
    Workload,
};

pub(super) async fn measure(work: &mut Workload) {
    work.measure(
        statement!("record_registered_session_title", PRIMARY),
        "new",
        &[
            Text("First"),
            Text("/project"),
            Text("Initial"),
            Text(REGISTERED),
            Text(PARENT),
        ],
        Changed(1),
    )
    .await;
    work.measure(
        statement!("update_session_title", PRIMARY),
        "current",
        &[
            Text("Second"),
            Number(1),
            Text("/project"),
            Text("Current"),
            Text(CLOSED),
            Text(PARENT),
            Text(MACHINE),
            Text(ENROLLMENT),
            Number(1),
            Number(1),
        ],
        Changed(1),
    )
    .await;
}
