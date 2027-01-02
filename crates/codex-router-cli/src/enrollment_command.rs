//! Interactive enrollment arguments and the device-approval journey.
use std::{ffi::OsString, future::Future, io::Write, path::PathBuf};

use clap::Parser;
use switchboard_credentials_store::{
    CredentialsStoreError, EnrollmentMetadataReadError, MachineIdentityError,
};
use switchboard_machine_enrollment::{
    ApprovedEnrollmentSaveFailure, CredentialStore, CredentialStoreError, DeviceInstructions,
    EnrollmentEnd, EnrollmentFailure, EnrollmentRequest, InvalidReason, MachineId, OrganizationId,
    SignInClient, SignInClientError, SignInDeployment, SignInFailure,
};
use switchboard_machine_enrollment_store::EnrollmentStoreCloseError;

use crate::enrollment_status::ENROLLED_TEXT;

pub(crate) const ENROLL_HELP: &str = "Usage: codex-router enroll --organization <uuid> --sign-in <https-origin> [--router-root <path>]\n\
Enroll this Mac in a Switchboard organization.\n";
pub(crate) const STATUS_HELP: &str = "Usage: codex-router enrollment status [--router-root <path>]\n\
Show the Router's link status and the enrollment stored on this Mac. Works with the Host running or stopped.\n";

/// The enroll command parses these values from the person's arguments.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnrollArguments {
    pub organization_id: OrganizationId,
    pub sign_in: SignInDeployment,
    pub router_root: Option<PathBuf>,
}

/// The enrollment status command parses these values from the person's arguments.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EnrollmentStatusArguments {
    pub router_root: Option<PathBuf>,
}

#[derive(Parser)]
#[command(
    name = "enroll",
    about = "Enroll this Mac in a Switchboard organization"
)]
struct EnrollOptions {
    #[arg(long)]
    organization: String,
    #[arg(long)]
    sign_in: String,
    #[arg(long, value_name = "PATH")]
    router_root: Option<PathBuf>,
}

#[derive(Parser)]
#[command(
    name = "status",
    about = "Show the Router's link status and stored enrollment"
)]
struct EnrollmentStatusOptions {
    #[arg(long, value_name = "PATH")]
    router_root: Option<PathBuf>,
}

/// The composition root supplies the Mac identity and store to the enroll command.
pub struct EnrollBindings<'input, Store> {
    pub machine_id: &'input MachineId,
    pub machine_label: &'input str,
    pub store: &'input Store,
}

/// The command emits these action-oriented messages without carrying raw arguments or replies.
#[derive(Debug, thiserror::Error)]
pub enum EnrollCommandError {
    #[error(
        "Use enroll --organization <organization-uuid> --sign-in <https-origin> [--router-root <path>]."
    )]
    Arguments,
    #[error("Copy the organization id from sign-in and pass it to --organization.")]
    Organization,
    #[error("Pass the HTTPS origin of sign-in to --sign-in.")]
    SignInOrigin,
    #[error("The sign-in client could not start. Check the sign-in origin and try again.")]
    Client,
    #[error("The enrollment output could not be written.")]
    Output,
    #[error("{}", describe_ending(*.0))]
    Enrollment(EnrollmentFailure),
    #[error("Use codex-router enrollment status [--router-root <path>].")]
    StatusArguments,
    #[error("{0}")]
    DebugRoot(&'static str),
    #[error("The Router state directory must be a private, absolute directory.")]
    InvalidRoot,
    #[error("The machine database and its SQLite sidecars must be regular files.")]
    InvalidDatabasePath,
    #[error("The Router state directory could not be opened.")]
    RootFilesystem(#[source] std::io::Error),
    #[error("The Mac's local identity could not be opened.")]
    MachineIdentity(#[source] MachineIdentityError),
    #[error("The enrollment store could not be opened.")]
    StoreOpen(#[source] CredentialsStoreError),
    #[error(
        "Enrollment was saved. The enrollment store could not close. Run enrollment status before trying again."
    )]
    StoreClose(#[source] EnrollmentStoreCloseError),
    #[error("The Mac's stored enrollment could not be read. Details: {0}.")]
    StatusRead(#[source] EnrollmentMetadataReadError),
    #[error("The Router's link status could not be read. Details: {0}.")]
    HostStatusRead(#[source] crate::host_command::operator_client::OperatorClientError),
}

impl EnrollArguments {
    pub fn parse(
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<Self, EnrollCommandError> {
        let options = EnrollOptions::try_parse_from(
            std::iter::once(OsString::from("enroll")).chain(arguments),
        )
        .map_err(|_| EnrollCommandError::Arguments)?;
        let organization_id = options
            .organization
            .parse()
            .map_err(|_| EnrollCommandError::Organization)?;
        let origin =
            reqwest::Url::parse(&options.sign_in).map_err(|_| EnrollCommandError::SignInOrigin)?;
        let sign_in =
            SignInDeployment::new(origin).map_err(|_| EnrollCommandError::SignInOrigin)?;
        Ok(Self {
            organization_id,
            sign_in,
            router_root: options.router_root,
        })
    }
}

impl EnrollmentStatusArguments {
    pub fn parse(
        arguments: impl IntoIterator<Item = OsString>,
    ) -> Result<Self, EnrollCommandError> {
        let options = EnrollmentStatusOptions::try_parse_from(
            std::iter::once(OsString::from("status")).chain(arguments),
        )
        .map_err(|_| EnrollCommandError::StatusArguments)?;
        Ok(Self {
            router_root: options.router_root,
        })
    }
}

pub(crate) fn create_sign_in_client(
    sign_in: &SignInDeployment,
    clock: std::sync::Arc<dyn router_clock::RuntimeClock + Send + Sync>,
) -> Result<SignInClient, EnrollCommandError> {
    SignInClient::new(sign_in.origin().clone(), clock).map_err(|error| match error {
        SignInClientError::InvalidIssuer => EnrollCommandError::SignInOrigin,
        SignInClientError::ClientSetup => EnrollCommandError::Client,
    })
}

pub async fn run_enroll(
    organization_id: OrganizationId,
    bindings: EnrollBindings<'_, impl CredentialStore>,
    client: &SignInClient,
    close_store: impl Future<Output = Result<(), EnrollmentStoreCloseError>>,
    output: &mut impl Write,
) -> Result<(), EnrollCommandError> {
    let request = EnrollmentRequest {
        machine_id: bindings.machine_id,
        machine_label: bindings.machine_label,
        organization_id,
    };
    let enrollment = client
        .enroll(request, bindings.store, |instructions| {
            show_device_instructions(output, instructions)
                .map_err(|_| EnrollmentFailure::Instructions)
        })
        .await;
    let closed = close_store.await;
    enrollment.map_err(EnrollCommandError::Enrollment)?;
    closed.map_err(EnrollCommandError::StoreClose)?;
    writeln!(output, "{ENROLLED_TEXT}").map_err(|_| EnrollCommandError::Output)
}

fn show_device_instructions(
    output: &mut impl Write,
    instructions: &DeviceInstructions,
) -> std::io::Result<()> {
    writeln!(output, "Open {}", instructions.verification_link)?;
    writeln!(output, "Code {}", instructions.user_code)?;
    output.flush()
}

fn describe_ending(failure: EnrollmentFailure) -> &'static str {
    match failure {
        EnrollmentFailure::NoDurableStore => {
            "This Mac has no durable credential store. Restore Keychain access before enrolling."
        }
        EnrollmentFailure::ReplacementConflict => {
            "Another enrollment changed this Mac's binding. Check the current enrollment before trying again."
        }
        EnrollmentFailure::GenerationExhausted => {
            "The enrollment store cannot advance. Contact the Router administrator."
        }
        EnrollmentFailure::Instructions => {
            "The sign-in instructions could not be shown. Restore terminal output and try again."
        }
        EnrollmentFailure::Store(CredentialStoreError::EnrollmentScopeMismatch) => {
            "Remove this machine first, then enroll it in the new organization or sign-in deployment."
        }
        EnrollmentFailure::AfterApproval(ApprovedEnrollmentSaveFailure::NotSaved(_)) => {
            "Sign-in approved this request. The save on this Mac failed. Check codex-router enrollment status before starting again."
        }
        EnrollmentFailure::AfterApproval(ApprovedEnrollmentSaveFailure::OutcomeUnknown(_)) => {
            "Sign-in approved this request. It is not known whether this Mac saved it. Check codex-router enrollment status and the enrollment at central before asking for another approval. Local status may show an older enrollment for the same organization."
        }
        EnrollmentFailure::Store(
            CredentialStoreError::Read
            | CredentialStoreError::Decode
            | CredentialStoreError::Replace
            | CredentialStoreError::Encode
            | CredentialStoreError::Remove
            | CredentialStoreError::CleanupTimedOut
            | CredentialStoreError::OutcomeNotKnown,
        ) => "The enrollment store is unavailable. Check Keychain access and try again.",
        EnrollmentFailure::SignIn(SignInFailure::Unavailable { .. }) => {
            "Sign-in is temporarily unavailable. Try enrolling again later."
        }
        EnrollmentFailure::SignIn(SignInFailure::Invalid { reason })
        | EnrollmentFailure::Ended(EnrollmentEnd::Invalid(reason)) => invalid_answer(reason),
        EnrollmentFailure::Ended(EnrollmentEnd::Denied) => {
            "The enrollment was denied in sign-in. Ask an approver before trying again."
        }
        EnrollmentFailure::Ended(EnrollmentEnd::Expired) => {
            "The device code expired. Run enroll again for a fresh code."
        }
        EnrollmentFailure::Ended(EnrollmentEnd::LocalCredentialLost) => {
            "The local credential was lost. Run enroll again."
        }
        EnrollmentFailure::Ended(EnrollmentEnd::RefreshClientDisabled) => {
            "Sign-in disabled this enrollment. Run enroll again to enroll this Mac."
        }
        EnrollmentFailure::Ended(
            EnrollmentEnd::RefreshRefused
            | EnrollmentEnd::Revoked
            | EnrollmentEnd::Inactive
            | EnrollmentEnd::EndedByCentral,
        ) => "Enrollment ended. Run enroll again to enroll this Mac.",
    }
}

fn invalid_answer(reason: InvalidReason) -> &'static str {
    match reason {
        InvalidReason::GrantRefused => {
            "Sign-in refused this device code. Run enroll again for a fresh code."
        }
        InvalidReason::InvalidClient | InvalidReason::InvalidRequest => {
            "Sign-in rejected the Router's request. Check the sign-in origin and report the error if it recurs."
        }
        InvalidReason::UnknownError
        | InvalidReason::MalformedAnswer
        | InvalidReason::UnexpectedStatus
        | InvalidReason::WrongEnrollment
        | InvalidReason::OversizedAnswer => {
            "Sign-in sent an unrecognized answer. Check the sign-in deployment before trying again."
        }
    }
}

#[cfg(test)]
#[path = "enrollment_command_test.rs"]
mod tests;

#[cfg(test)]
#[path = "enrollment_journey_test.rs"]
mod journey_tests;
