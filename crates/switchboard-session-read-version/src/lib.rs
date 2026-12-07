//! The session read contract's version policy: which read-contract versions the Router
//! serves, and how an item kind or tool action newer than a reader's version is handed
//! out as "other" (session-stream R26, M14). The Host only constructs and injects it.

mod session_item_version_fallback;

pub use session_item_version_fallback::{
    ItemPublishSink, PublishedKind, ReadProtocolVersion, ReadVersionError, ReadVersionTable,
    ReadVersionTableError, SessionReadAssembler,
};
