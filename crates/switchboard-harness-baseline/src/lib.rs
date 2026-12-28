//! The Router's servers in the settings of Claude and Codex, and which programs a Router started.
//! One owner for the names; no file is read or written here.

mod codex;
mod router_descent;
mod router_servers;

pub use codex::codex_thread_servers;
pub use router_descent::{RouterDescent, RunningProgram, router_descent};
pub use router_servers::{RouterTools, is_router_address_of_this_mac, json_server_url};
