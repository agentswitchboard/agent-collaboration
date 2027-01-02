use collaboration_central_conformance::approval_link_scenarios::ApprovalLinkFixture;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::{
        Person,
        approval_socket::{PersonApprovalEndpoint, PersonApprovalSocket},
        person_approval_races::{
            DecisionCompetitor, DecisionRaceOrder, OwnerDecisionRaceStep, PersonApprovalPause,
            PersonApprovalRaceFixture, RacePauseStep, check_approval_lease, check_decision_race,
            check_person_session_race, check_record_owner_decision, check_work_log_deletion,
        },
    },
};
use serde_json::Value;

use super::Fixture;

impl PersonApprovalRaceFixture for Fixture {
    type Link = Self;

    async fn lease_cost(&self, completed: Option<&'static str>) -> Result<()> {
        let sample: Option<[u64; 2]> = self
            .runtime()
            .control("lease-cost", &completed.is_none())
            .await?;
        match (completed, sample) {
            (None, None) => Ok(()),
            (Some(operation), Some([reads, writes])) => {
                println!("DO {operation} rowsRead={reads} rowsWritten={writes}");
                if self
                    .lease_costs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(operation, [reads, writes])
                    .is_some()
                {
                    return Err("repeated operation in lease cost window".into());
                }
                if reads == 0 || writes > 128 || (operation != "ListApprovalLeases" && writes == 0)
                {
                    return Err(format!(
                        "unexpected DO work for {operation}: {reads} read, {writes} written"
                    )
                    .into());
                }
                Ok(())
            }
            _ => Err("lease cost observation window was lost or nested".into()),
        }
    }

    fn link(&self) -> &Self::Link {
        self
    }

    async fn connect_person(&self, person: &Person) -> Result<PersonApprovalSocket> {
        PersonApprovalEndpoint {
            client: &self.client,
            origin: self.host.public_origin(),
            now_seconds: self.now_seconds(),
        }
        .connect(person)
        .await
    }

    async fn post_private(
        &self,
        path: &str,
        body: &Value,
        headers: Vec<(&'static str, String)>,
    ) -> Result<(u16, Vec<u8>)> {
        let mut request = self
            .client
            .post(format!("{}{path}", self.host.signin_origin()))
            .json(body);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request.send().await?;
        if response
            .headers()
            .get("x-collaboration-central-entry")
            .is_none_or(|value| value != "collaboration-central-link-entry")
        {
            return Err("person Decide did not reach the Workerd sign-in entrypoint".into());
        }
        Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
    }

    async fn control_pause(&self, point: PersonApprovalPause, step: RacePauseStep) -> Result<()> {
        let point = match point {
            PersonApprovalPause::BeforeTurn => "beforePersonApprovalTurn",
            PersonApprovalPause::AfterCommit => "afterPersonApprovalCommit",
        };
        let operation = match step {
            RacePauseStep::Arm => "hold-central",
            RacePauseStep::Wait => "until-held-central",
            RacePauseStep::Release => "release-central",
        };
        if !self.runtime().control::<bool>(operation, &point).await? {
            return Err(format!("Workerd did not {operation} at {point}").into());
        }
        Ok(())
    }

    async fn redeliver_alarm(&self) -> Result<()> {
        self.runtime().after_event().await?;
        Ok(())
    }
}

#[tokio::test]
async fn approval_lease_on_workerd() -> Result<()> {
    let small = lease_cost_at(100).await?;
    let large = lease_cost_at(5000).await?;
    for operation in [
        "GrantApprovalLease",
        "ActivateApprovalLeaseAck",
        "Raise",
        "ListApprovalLeases",
        "RevokeApprovalLease",
    ] {
        let [reads, writes] = *small.get(operation).ok_or("missing small cost")?;
        let [later, changed] = *large.get(operation).ok_or("missing large cost")?;
        if later >= 2 * reads
            || (writes == 0 && changed != 0)
            || (writes > 0 && changed >= 2 * writes)
        {
            return Err(format!(
                "DO {operation} growth: reads {reads}->{later}, writes {writes}->{changed}"
            )
            .into());
        }
    }
    Ok(())
}

async fn lease_cost_at(rows: u64) -> Result<std::collections::BTreeMap<&'static str, [u64; 2]>> {
    use central_storage::{
        AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
        StatementBatch,
    };
    let fixture = Fixture::with_production_dispatcher().await?;
    let target = fixture.target()?;
    let unrelated = "019f0000-0000-7000-8000-00000000f992";
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let count = SqlValue::Integer(i64::try_from(rows)?.try_into()?);
    let timestamp = "2030-03-17T17:46:40.000Z";
    let seed = fixture.runtime().run_batch(StatementBatch {
        alarm:AlarmUpdate::Unchanged,
        statements:vec![
            GuardedStatement { statement:Statement {
                sql:"INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Unrelated','active',?,?)",
                args:vec![text(unrelated),text(timestamp),text(timestamp)]},expect:RowExpectation::Exactly(1)},
            GuardedStatement { statement:Statement {
                sql:"WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?)
                    INSERT INTO approval_grant_leases(approval_grant_lease_id,organization_id,workspace_id,issuer_person_id,
                    issuer_org_revision,issuer_person_revision,issuer_membership_generation,issuer_workspace_auth_epoch,
                    target_kind,target_session_id,duration_preset,duration_ms,granted_at_ms,hard_expires_at_ms,state,created_at,updated_at)
                    SELECT printf('019ac19f-aa00-7000-9300-%012x',i),?,?,'019f0000-0000-7000-8000-00000000f993',
                    1,1,1,1,'top_session',printf('019ac19f-aa00-7000-9400-%012x',i),'24h',86400000,?,?,'active',?,? FROM seq",
                args:vec![count.clone(),text(fixture.organization.as_str()),text(unrelated),
                    SqlValue::Integer((fixture.now_seconds()*1000).try_into()?),
                    SqlValue::Integer((fixture.now_seconds()*1000+86_400_000).try_into()?),text(timestamp),text(timestamp)]},
                expect:RowExpectation::Exactly(rows)},
            GuardedStatement { statement:Statement {
                sql:"WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<?)
                    INSERT INTO approval_grant_lease_activations(activation_id,approval_grant_lease_id,organization_id,
                        machine_id,enrollment_id,router_run_id,activation_state,armed_at_ms,created_at,updated_at)
                    SELECT printf('019ac19f-aa00-7000-9500-%012x',i),printf('019ac19f-aa00-7000-9300-%012x',i),
                    ?,?,?,?,'armed',?,?,? FROM seq",
                args:vec![count,text(fixture.organization.as_str()),text(target.machine_id.as_str()),
                    text(target.enrollment_id.as_str()),text(target.router_run.as_str()),
                    SqlValue::Integer((fixture.now_seconds()*1000).try_into()?),text(timestamp),text(timestamp)]},
                expect:RowExpectation::Exactly(rows)}
        ],
    }).await?;
    if !matches!(seed, BatchOutcome::Applied { .. }) {
        return Err(format!("failed to seed {rows} unrelated activations: {seed:?}").into());
    }
    println!("unrelated live leases on same run={rows}");
    let url = fixture.link_url(fixture.organization.as_str());
    let result = check_approval_lease(&fixture, &fixture.client, &url).await;
    let costs = fixture
        .lease_costs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    fixture.close().await?;
    result?;
    Ok(costs)
}

async fn check(competitor: DecisionCompetitor, order: DecisionRaceOrder) -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = check_decision_race(&fixture, competitor, order).await;
    fixture.close().await?;
    observed
}

macro_rules! race_tests {
    ($competitor:ident, $competitor_first:ident, $person_first:ident) => {
        #[tokio::test]
        async fn $competitor_first() -> Result<()> {
            check(
                DecisionCompetitor::$competitor,
                DecisionRaceOrder::CompetitorFirst,
            )
            .await
        }

        #[tokio::test]
        async fn $person_first() -> Result<()> {
            check(
                DecisionCompetitor::$competitor,
                DecisionRaceOrder::PersonFirst,
            )
            .await
        }
    };
}

race_tests!(
    Stop,
    socket_stop_before_person_decide,
    socket_person_decide_before_stop
);
race_tests!(
    Deadline,
    socket_deadline_before_person_decide,
    socket_person_decide_before_deadline
);
race_tests!(
    EnrollmentEnd,
    socket_enrollment_end_before_person_decide,
    socket_person_decide_before_enrollment_end
);

async fn check_person_session(order: DecisionRaceOrder) -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let result = check_person_session_race(&fixture, order).await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn delete_work_log_text_scrubs_both_stores_and_preserves_replay() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let runtime = fixture.runtime();
    let observed = check_work_log_deletion(&fixture, async |workspace, statement| {
        runtime.inspect_workspace(workspace, statement).await
    })
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn record_owner_decision_rolls_back_and_replays_through_workerd_links() -> Result<()> {
    let fixture = Fixture::with_persistent_production_dispatcher().await?;
    let runtime = fixture.runtime();
    let observed = check_record_owner_decision(
        &fixture,
        async |workspace, statement| runtime.inspect_workspace(workspace, statement).await,
        async |workspace, batch| runtime.workspace_batch(workspace, batch).await,
        async |entry| {
            let request: workspace_ids::RequestId = entry.as_str().parse()?;
            if !runtime.control::<bool>("lose-reply", &request).await? {
                return Err("Workerd refused the lost-reply control".into());
            }
            Ok(())
        },
        async |workspace, step| {
            let pause = || serde_json::json!({"workspace":workspace,"point":"afterReads"});
            let (control, input) = match step {
                OwnerDecisionRaceStep::ArmAfterReads => ("hold", pause()),
                OwnerDecisionRaceStep::UntilHeld => ("until-held", pause()),
                OwnerDecisionRaceStep::UntilBothWaiting => (
                    "until-waiting",
                    serde_json::json!({"workspace":workspace,"count":2}),
                ),
                OwnerDecisionRaceStep::Release => ("release", pause()),
            };
            if !runtime.control::<bool>(control, &input).await? {
                return Err(
                    format!("Workerd refused {control} for the owner-decision race").into(),
                );
            }
            Ok(())
        },
    )
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn session_decide_before_socket_person_decide() -> Result<()> {
    check_person_session(DecisionRaceOrder::CompetitorFirst).await
}

#[tokio::test]
async fn socket_person_decide_before_session_decide() -> Result<()> {
    check_person_session(DecisionRaceOrder::PersonFirst).await
}

#[path = "approval_uncapped.rs"]
mod approval_uncapped;
