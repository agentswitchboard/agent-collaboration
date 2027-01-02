use super::{
    Arc, DbWriteActorRuntime, DbWriteCommand, DbWriteQueueItem, DbWriteRepository, Instant, Mutex,
    Ordering, PROVIDER_EXHAUSTION_QUEUE_NAME, QueueDegradedReason, QueueLagEvent,
    QueuedDbWriteCommand, RouteBand, RouteBandQueueDegradedReason, RouteBandQueueHealth,
    clear_route_band_queue_degraded_for_queue, emit_db_write_queue_degraded,
    emit_db_write_queue_lag_observed, mark_route_band_queue_degraded_for_queue, mpsc,
    route_band_queue_health_key_prefix,
};

pub(super) async fn run_db_write_actor(mut runtime: DbWriteActorRuntime) {
    let mut provider_exhaustion_done = false;
    let mut affinity_owner_done = false;
    let mut active_mirror_done = false;
    let mut draining = false;
    while !(provider_exhaustion_done && affinity_owner_done && active_mirror_done) {
        tokio::select! {
            biased;
            () = runtime.shutdown.cancelled(), if !draining => {
                draining = true;
                runtime.provider_exhaustion_receiver.close();
                runtime.affinity_owner_receiver.close();
                runtime.active_mirror_receiver.close();
            }
            command = runtime.provider_exhaustion_receiver.recv(), if !provider_exhaustion_done => {
                provider_exhaustion_done = !handle_db_write_actor_command(
                    runtime.repository.as_ref(),
                    command,
                    &mut runtime.provider_exhaustion_receiver,
                    &runtime.route_band_queue_health,
                    runtime.low_water_depth,
                    &runtime.last_queue_lag_event,
                ).await;
            }
            command = runtime.affinity_owner_receiver.recv(), if !affinity_owner_done => {
                affinity_owner_done = !handle_db_write_actor_command(
                    runtime.repository.as_ref(),
                    command,
                    &mut runtime.affinity_owner_receiver,
                    &runtime.route_band_queue_health,
                    runtime.low_water_depth,
                    &runtime.last_queue_lag_event,
                ).await;
            }
            command = runtime.active_mirror_receiver.recv(), if !active_mirror_done => {
                active_mirror_done = !handle_db_write_actor_command(
                    runtime.repository.as_ref(),
                    command,
                    &mut runtime.active_mirror_receiver,
                    &runtime.route_band_queue_health,
                    runtime.low_water_depth,
                    &runtime.last_queue_lag_event,
                ).await;
            }
        }
    }
    runtime.closed.store(true, Ordering::Release);
}

async fn handle_db_write_actor_command(
    repository: &dyn DbWriteRepository,
    item: Option<DbWriteQueueItem>,
    receiver: &mut mpsc::Receiver<DbWriteQueueItem>,
    route_band_queue_health: &RouteBandQueueHealth,
    low_water_depth: usize,
    last_queue_lag_event: &Arc<Mutex<Option<QueueLagEvent>>>,
) -> bool {
    let Some(item) = item else {
        return false;
    };
    let Some(QueuedDbWriteCommand {
        command,
        enqueued_at,
    }) = item.into_write()
    else {
        return true;
    };
    let queue_lag_event = emit_db_write_queue_lag_observed(
        command.queue_name(),
        command.route_band_label(),
        "processing",
        queue_lag_millis_since(enqueued_at),
    );
    {
        match last_queue_lag_event.lock() {
            Ok(mut last_queue_lag_event) => {
                *last_queue_lag_event = Some(queue_lag_event);
            }
            Err(error) => {
                tracing::warn!(
                    error.class = "db_write_actor_queue_lag_event_lock_poisoned",
                    error.message = %error,
                    "codex_router.db_write_actor_queue_lag_event_dropped"
                );
            }
        }
    }
    let command_result = handle_db_write_command(repository, command).await;
    apply_db_write_command_result(
        command_result,
        route_band_queue_health,
        receiver.capacity(),
        receiver.max_capacity(),
        low_water_depth,
    );
    true
}

pub(super) fn queue_lag_millis_since(enqueued_at: Instant) -> u64 {
    u64::try_from(enqueued_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn apply_db_write_command_result(
    command_result: DbWriteCommandResult,
    route_band_queue_health: &RouteBandQueueHealth,
    receiver_capacity: usize,
    receiver_max_capacity: usize,
    low_water_depth: usize,
) {
    match command_result {
        DbWriteCommandResult::Succeeded {
            route_band,
            queue_name,
        } => {
            let queued_depth = receiver_max_capacity.saturating_sub(receiver_capacity);
            if queued_depth <= low_water_depth
                && !closed_queue_degraded(route_band_queue_health, route_band)
            {
                let _clear_result = clear_route_band_queue_degraded_for_queue(
                    route_band_queue_health,
                    route_band,
                    queue_name,
                );
            }
        }
        DbWriteCommandResult::SucceededNoRoutingEffect => {}
        DbWriteCommandResult::Failed(command) => {
            if let Some(route_band) = command.routing_degraded_route_band() {
                let _mark_result = mark_route_band_queue_degraded_for_queue(
                    route_band_queue_health,
                    route_band,
                    command.queue_name(),
                    RouteBandQueueDegradedReason::DbWriteFailed,
                    command.observed_unix_seconds(),
                );
            }
            let _event = emit_db_write_queue_degraded(
                command.queue_name(),
                command.route_band_label(),
                QueueDegradedReason::WriteFailed,
                receiver_max_capacity,
            );
        }
    }
}

fn route_band_queue_degraded_reason_is(
    route_band_queue_health: &RouteBandQueueHealth,
    route_band: RouteBand,
    reason: RouteBandQueueDegradedReason,
) -> bool {
    let Ok(queue_health) = route_band_queue_health.lock() else {
        return true;
    };
    let prefix = route_band_queue_health_key_prefix(route_band);
    queue_health
        .iter()
        .filter(|(key, _state)| key.as_str() == route_band.as_str() || key.starts_with(&prefix))
        .any(|(_key, state)| state.reason() == reason)
}

pub(super) async fn handle_db_write_command(
    repository: &dyn DbWriteRepository,
    command: DbWriteCommand,
) -> DbWriteCommandResult {
    match command {
        DbWriteCommand::ProviderQuotaExhausted {
            account_id,
            route_band,
            classification,
            observed_unix_seconds,
        } => {
            let result = repository
                .record_provider_quota_exhausted(
                    account_id.clone(),
                    route_band,
                    classification,
                    observed_unix_seconds,
                )
                .await;
            if result.is_ok() {
                return DbWriteCommandResult::Succeeded {
                    route_band,
                    queue_name: PROVIDER_EXHAUSTION_QUEUE_NAME,
                };
            }
            DbWriteCommandResult::Failed(DbWriteCommand::ProviderQuotaExhausted {
                account_id,
                route_band,
                classification,
                observed_unix_seconds,
            })
        }
        DbWriteCommand::PreviousResponseAffinityOwner { owner } => {
            let result = repository
                .record_previous_response_affinity_owner(owner.clone())
                .await;
            if result.is_ok() {
                return DbWriteCommandResult::Succeeded {
                    route_band: owner.route_band(),
                    queue_name: "affinity_owner",
                };
            }
            DbWriteCommandResult::Failed(DbWriteCommand::PreviousResponseAffinityOwner { owner })
        }
        DbWriteCommand::SessionAccountAffinity {
            route_band,
            affinity,
        } => {
            let result = repository
                .record_session_account_affinity(affinity.clone())
                .await;
            if result.is_ok() {
                return DbWriteCommandResult::SucceededNoRoutingEffect;
            }
            DbWriteCommandResult::Failed(DbWriteCommand::SessionAccountAffinity {
                route_band,
                affinity,
            })
        }
        DbWriteCommand::ActiveClientAcquired {
            route_band,
            process_run_id,
            reservation_id,
            account_id,
            acquired_unix_seconds,
            active_pressure,
        } => {
            let result = repository
                .record_active_client_acquired(
                    route_band,
                    process_run_id.clone(),
                    reservation_id.clone(),
                    account_id.clone(),
                    acquired_unix_seconds,
                    active_pressure,
                )
                .await;
            if result.is_ok() {
                return DbWriteCommandResult::SucceededNoRoutingEffect;
            }
            DbWriteCommandResult::Failed(DbWriteCommand::ActiveClientAcquired {
                route_band,
                process_run_id,
                reservation_id,
                account_id,
                acquired_unix_seconds,
                active_pressure,
            })
        }
        DbWriteCommand::ActiveClientReleased {
            route_band,
            process_run_id,
            reservation_id,
            released_unix_seconds,
        } => {
            let result = repository
                .record_active_client_released(
                    route_band,
                    process_run_id.clone(),
                    reservation_id.clone(),
                    released_unix_seconds,
                )
                .await;
            if result.is_ok() {
                return DbWriteCommandResult::SucceededNoRoutingEffect;
            }
            DbWriteCommandResult::Failed(DbWriteCommand::ActiveClientReleased {
                route_band,
                process_run_id,
                reservation_id,
                released_unix_seconds,
            })
        }
    }
}

pub(super) enum DbWriteCommandResult {
    Succeeded {
        route_band: RouteBand,
        queue_name: &'static str,
    },
    SucceededNoRoutingEffect,
    Failed(DbWriteCommand),
}

fn closed_queue_degraded(
    route_band_queue_health: &RouteBandQueueHealth,
    route_band: RouteBand,
) -> bool {
    route_band_queue_degraded_reason_is(
        route_band_queue_health,
        route_band,
        RouteBandQueueDegradedReason::DbWriteQueueClosed,
    )
}
