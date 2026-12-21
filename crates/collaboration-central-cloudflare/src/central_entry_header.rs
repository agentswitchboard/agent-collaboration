/// Marks a request built by a trusted Worker entry.
pub(crate) const CENTRAL_ENTRY_HEADER: &str = "x-central-entry";
pub(crate) const KEK_LEDGER_BINDING: &str = "KEK_LEDGER";
pub(crate) const KEK_LEDGER_GLOBAL_NAME: &str = "global";
pub(crate) const KEK_LEDGER_TARGET_HEADER: &str = "x-kek-ledger-target";

pub(crate) fn empty_response(status: u16) -> worker::Result<worker::Response> {
    worker::Response::empty().map(|response| response.with_status(status))
}
