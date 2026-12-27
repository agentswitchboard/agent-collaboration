//! Whose server stands under one of our names.

use switchboard_harness_baseline::{PlainServer, RouterEndpoints, RouterTools};

/// What an address under one of the plain names is. Without the running Router's address,
/// any address of a Router on this Mac counts.
pub(crate) fn kind_of(
    router: Option<&RouterEndpoints>,
    name: &str,
    url: Option<&str>,
) -> PlainServer {
    let Some(tools) = RouterTools::ALL
        .into_iter()
        .find(|tools| tools.plain_server() == name)
    else {
        return PlainServer::Persons;
    };
    let nowhere = RouterEndpoints::at(([127, 0, 0, 1], 0).into(), |_| "/");
    match router.unwrap_or(&nowhere).plain_server(tools, url) {
        PlainServer::Earlier if router.is_none() => PlainServer::Current,
        kind => kind,
    }
}
