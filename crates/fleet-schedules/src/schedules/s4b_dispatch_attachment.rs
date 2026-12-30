use super::{
    CentralSessionId, CentralTransaction, ColumnIndex, Database, Decode, DispatchTarget,
    DispatchedRunAttachment, Encode, IntoArguments, MacConnection, MachineId, ScheduleRepository,
    SessionRef, StoreFailure, Type,
};
pub(super) async fn resolve_dispatch_attachment<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    target_central_session_id: Option<&CentralSessionId>,
    fallback: &SessionRef,
    fresh: bool,
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
    missing_live_attachment: &mut Option<CentralSessionId>,
) -> Result<(MacConnection, Option<DispatchedRunAttachment>), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    if fresh
        && repository
            .anchor_workspace(target_central_session_id)
            .await?
            .is_none()
    {
        return Ok((MacConnection::SessionClosed, None));
    }
    let attachment = match target_central_session_id {
        Some(central_id) => match repository.dispatch_target(central_id).await? {
            DispatchTarget::Attached(live) => live,
            DispatchTarget::Closed => return Ok((MacConnection::SessionClosed, None)),
            DispatchTarget::Unavailable => {
                *missing_live_attachment = Some(central_id.clone());
                return Ok((MacConnection::Offline, None));
            }
        },
        None => DispatchedRunAttachment {
            target: fallback.clone(),
            enrollment_id: None,
            attachment_generation: None,
        },
    };
    let mac = connection(connected, &attachment.target.machine_id);
    Ok((mac, Some(attachment)))
}

pub(super) async fn resolve_starting_recovery_attachment<T: CentralTransaction>(
    repository: &mut ScheduleRepository<'_, T>,
    target_central_session_id: Option<&CentralSessionId>,
    dispatched_attachment: Option<&DispatchedRunAttachment>,
    fallback: &SessionRef,
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
) -> Result<(MacConnection, Option<DispatchedRunAttachment>), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    match target_central_session_id {
        Some(central_id) => {
            let Some(saved) = dispatched_attachment else {
                return Ok((MacConnection::Offline, None));
            };
            let live = repository
                .resolve_live_session_attachment(central_id)
                .await?;
            if live.as_ref() != Some(saved) {
                return Ok((MacConnection::Offline, None));
            }
            let mac = connection(connected, &saved.target.machine_id);
            Ok((mac, Some(saved.clone())))
        }
        None => {
            let target = dispatched_attachment.map_or(fallback, |saved| &saved.target);
            let mac = connection(connected, &target.machine_id);
            Ok((
                mac,
                Some(DispatchedRunAttachment {
                    target: target.clone(),
                    enrollment_id: None,
                    attachment_generation: None,
                }),
            ))
        }
    }
}

fn connection(
    connected: &(dyn Fn(&MachineId) -> bool + Sync),
    machine: &MachineId,
) -> MacConnection {
    if connected(machine) {
        MacConnection::Connected
    } else {
        MacConnection::Offline
    }
}
