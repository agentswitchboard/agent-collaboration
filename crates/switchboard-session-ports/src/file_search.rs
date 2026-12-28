//! The session folder belongs to the Mac that serves the ticket.
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, atomic::AtomicBool},
};
use switchboard_session_payloads::session_client::{FileFilter, FileResults};
pub trait SessionFileSearch: Send + Sync {
    fn find_files(
        &self,
        folder: String,
        query: String,
        kind: FileFilter,
        limit: u8,
        cancelled: Arc<AtomicBool>,
    ) -> Pin<Box<dyn Future<Output = Option<FileResults>> + Send + '_>>;
}
