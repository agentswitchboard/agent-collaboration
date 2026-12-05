//! Keychain-free observation of the Mac's stored enrollment metadata.

use std::path::Path;

use switchboard_credentials_store::{
    EnrollmentMetadataQueryError, EnrollmentMetadataReadError, MachineEnrollmentMetadataRow,
    read_machine_enrollment_row, read_machine_enrollment_row_in_directory,
};
use switchboard_machine_enrollment::{EnrollmentMetadata, MachineId};

use crate::enrollment_row_mapping::enrollment_metadata;

/// The distinction between missing files, a missing identity, and a stored state.
#[derive(Debug)]
pub enum MachineEnrollmentStatus {
    DatabaseAbsent,
    MachineAbsent,
    Present {
        machine_id: MachineId,
        metadata: EnrollmentMetadata,
    },
}

/// Observes enrollment without initializing storage or reading a credential.
pub async fn read_machine_enrollment_status(
    database: &Path,
) -> Result<MachineEnrollmentStatus, EnrollmentMetadataReadError> {
    project_status(read_machine_enrollment_row(database).await?)
}

/// Observes enrollment in `<directory>/credentials.sqlite` without initializing storage,
/// falling back read-only to legacy `machine_local.sqlite` before upgrade.
pub async fn read_machine_enrollment_status_in_directory(
    directory: &Path,
) -> Result<MachineEnrollmentStatus, EnrollmentMetadataReadError> {
    project_status(read_machine_enrollment_row_in_directory(directory).await?)
}

fn project_status(
    row: MachineEnrollmentMetadataRow,
) -> Result<MachineEnrollmentStatus, EnrollmentMetadataReadError> {
    Ok(match row {
        MachineEnrollmentMetadataRow::DatabaseAbsent => MachineEnrollmentStatus::DatabaseAbsent,
        MachineEnrollmentMetadataRow::MachineAbsent => MachineEnrollmentStatus::MachineAbsent,
        MachineEnrollmentMetadataRow::Found {
            machine_id,
            enrollment,
        } => MachineEnrollmentStatus::Present {
            metadata: enrollment_metadata(enrollment, &machine_id)
                .map_err(EnrollmentMetadataQueryError::from)?,
            machine_id,
        },
    })
}
