//! The shared person admission vocabulary: refusals and the retained floors.
pub use fleet_signin::person_proof::{
    AdmissionRefusal, FloorRevision, OrganizationFloor, OrganizationFloorState, PersonFloor,
    PersonFloorState, SECOND_FACTOR_WINDOW_SECONDS,
};

#[cfg(test)]
#[path = "request_admission_test.rs"]
mod tests;
