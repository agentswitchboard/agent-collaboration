use collaboration_central_conformance::approval_link_scenarios::ApprovalLinkFixture;
use collaboration_central_conformance::{
    ConformanceResult as Result,
    signin_fixtures::{
        Person,
        approval_socket::{PersonApprovalEndpoint, PersonApprovalSocket},
        person_approval_races::{
            DecisionCompetitor, DecisionRaceOrder, OwnerDecisionRaceStep, PersonApprovalPause,
            PersonApprovalRaceFixture, RacePauseStep, check_decision_race,
            check_person_session_race, check_record_owner_decision, check_work_log_deletion,
        },
    },
};
use serde_json::Value;

use super::Fixture;

impl PersonApprovalRaceFixture for Fixture {
    type Link = Self;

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
