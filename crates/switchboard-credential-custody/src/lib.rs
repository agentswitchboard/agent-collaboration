//! Local secret custody and single-use onboarding handoffs.
#![cfg_attr(
    not(feature = "test-support"),
    doc = r#"
The default library exposes neither an in-memory secret store nor a browser sealer.

```compile_fail,E0432
use switchboard_credential_custody::MemorySecretCustodyBackend;
```

```compile_fail,E0432
use switchboard_credential_custody::seal_onboarding_secret_for_challenge;
```
"#
)]
#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

mod custody_backend;
mod data_key;
mod error;
mod handoff_identity;
mod keychain_backend;
#[cfg(unix)]
mod keychain_custody_store;
mod onboarding_handoff;
#[cfg(unix)]
mod private_directory;
mod sealed_envelope;
#[cfg(unix)]
mod sealed_file;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
mod typed_sealers;

pub use custody_backend::*;
pub use data_key::*;
pub use error::*;
pub use handoff_identity::*;
pub use keychain_backend::*;
#[cfg(unix)]
pub use keychain_custody_store::open_platform_keychain_custody_for_production;
pub use onboarding_handoff::*;
#[cfg(unix)]
pub use private_directory::{
    MissingFolder, ensure_private_child, ensure_private_directory, open_grouping_child,
    open_owned_directory, open_private_child, open_private_directory, open_private_file,
    open_router_directory,
};
pub use sealed_envelope::encode_lp_fields;
#[cfg(unix)]
pub use sealed_file::*;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::*;
pub use typed_sealers::*;
