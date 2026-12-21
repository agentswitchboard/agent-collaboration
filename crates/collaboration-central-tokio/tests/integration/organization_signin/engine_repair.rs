use super::person_link_edges::with_host;
use super::support::A;
use central_storage::AlarmPublicationFailure;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::engine_repair::{self, RepairFault},
};
use fleet_runtime::{EngineCommitFault, EngineCommitFaultKind};

#[tokio::test]
async fn native_engine_repair_reads() -> Result<()> {
    with_host(async |host| engine_repair::reads(host).await).await
}

#[tokio::test]
async fn native_engine_repair_permission() -> Result<()> {
    with_host(async |host| engine_repair::permission(host).await).await
}

#[tokio::test]
async fn native_engine_repair_step_up() -> Result<()> {
    with_host(async |host| engine_repair::step_up(host).await).await
}

#[tokio::test]
async fn native_engine_repair_refusals() -> Result<()> {
    with_host(async |host| engine_repair::refusals(host).await).await
}

#[tokio::test]
async fn native_engine_repair_stale_floor() -> Result<()> {
    with_host(async |host| engine_repair::stale_floor(host).await).await
}

#[tokio::test]
async fn native_engine_repair_answer_loss() -> Result<()> {
    with_host(async |host| {
        engine_repair::fault(host, RepairFault::AnswerLost, async |operation| {
            let fault = EngineCommitFault {
                key: collaboration_central_core::engine_probe::InstanceKey(operation.to_owned()),
                kind: EngineCommitFaultKind::AppliedAnswerLost,
            };
            host.inner
                .runtime(A)
                .await?
                .runtime()
                .statement_host()
                .inject_engine_commit_fault(fault);
            Ok(())
        })
        .await
    })
    .await
}

#[tokio::test]
async fn native_engine_repair_alarm_failure() -> Result<()> {
    with_host(async |host| {
        let failure = AlarmPublicationFailure::NoLaterGridMark;
        engine_repair::fault(host, RepairFault::AlarmFailedAfterCommit, async |_| {
            host.inner
                .runtime(A)
                .await?
                .runtime()
                .statement_host()
                .fail_next_alarm_publication(failure);
            Ok(())
        })
        .await?;
        let recorded = host
            .inner
            .runtime(A)
            .await?
            .runtime()
            .statement_host()
            .take_alarm_publication_failures();
        if recorded != [failure, failure] {
            return Err(format!("expected both publication failures, got {recorded:?}").into());
        }
        Ok(())
    })
    .await
}
