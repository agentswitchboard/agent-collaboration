//! Core's composition of signed-person admission and Fleet trust.
mod identity;
mod sign_in_verification;

pub use identity::{OrganizationIdentity, OrganizationIdentityRefusal, ProvisioningStampAction};
pub use sign_in_verification::{
    McpTokenVerifiers, PersonLinkAudiences, SignInVerification, SignInVerifiers,
};
