//! The Router's servers in the settings of Claude and Codex. One owner for the names; no file
//! is read or written here.

mod codex;
mod router_servers;

pub use codex::codex_thread_servers;
pub use router_servers::{RouterTools, is_router_address_of_this_mac, json_server_url};
