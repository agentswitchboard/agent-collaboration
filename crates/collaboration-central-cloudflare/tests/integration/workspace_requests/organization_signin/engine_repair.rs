use super::person_link_edges::with_host;
use central_storage::AlarmPublicationFailure;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::person_link::engine_repair::{self, RepairFault},
};
use fleet_runtime::{EngineCommitFault, EngineCommitFaultKind};

#[tokio::test]
async fn workerd_engine_repair_reads() -> Result<()> {
    with_host(async |host| engine_repair::reads(host).await).await
}

#[tokio::test]
async fn workerd_engine_repair_permission() -> Result<()> {
    with_host(async |host| engine_repair::permission(host).await).await
}

#[tokio::test]
async fn workerd_engine_repair_step_up() -> Result<()> {
    with_host(async |host| engine_repair::step_up(host).await).await
}

#[tokio::test]
async fn workerd_engine_repair_refusals() -> Result<()> {
    with_host(async |host| engine_repair::refusals(host).await).await
}

#[tokio::test]
async fn workerd_engine_repair_stale_floor() -> Result<()> {
    with_host(async |host| engine_repair::stale_floor(host).await).await
}

#[tokio::test]
async fn workerd_engine_repair_answer_loss() -> Result<()> {
    with_host(async |host| {
        engine_repair::fault(host, RepairFault::AnswerLost, async |operation| {
            let fault = EngineCommitFault {
                key: collaboration_central_core::engine_probe::InstanceKey(operation.to_owned()),
                kind: EngineCommitFaultKind::AppliedAnswerLost,
            };
            host.inner
                .runtime()
                .await
                .inject_engine_commit_fault(fault)
                .await;
            Ok(())
        })
        .await
    })
    .await
}

#[tokio::test]
async fn workerd_engine_repair_alarm_failure() -> Result<()> {
    with_host(async |host| {
        let failure = AlarmPublicationFailure::NoLaterGridMark;
        engine_repair::fault(host, RepairFault::AlarmRolledBack, async |_| {
            if !host
                .inner
                .runtime()
                .await
                .control::<bool>("fail-next-write-alarm-decision", &failure)
                .await?
            {
                return Err("failed to arm alarm decision".into());
            }
            Ok(())
        })
        .await
    })
    .await
}
