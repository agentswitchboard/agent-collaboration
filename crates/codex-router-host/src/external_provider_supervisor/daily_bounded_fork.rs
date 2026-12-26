//! A child first loaded in its parent's full mode must be bounded before its first prompt.
use super::{DriverScenario, daily_driver_fixture::frames, run_driver};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use serde_json::json;
use std::path::Path;

#[tokio::test]
async fn id_only_fork_of_an_open_full_access_parent_bounds_the_first_prompt() {
    Box::pin(run_driver(DriverScenario::ForkWithoutModes {
        archived: false,
    }))
    .await;
}

#[tokio::test]
async fn id_only_fork_of_an_archived_full_access_parent_bounds_the_first_prompt() {
    Box::pin(run_driver(DriverScenario::ForkWithoutModes {
        archived: true,
    }))
    .await;
}

pub(super) fn script(setup: AcpFixtureScript, path: &Path, archived: bool) -> AcpFixtureScript {
    let parent = json!({"sessionId":"main-session"});
    let child = json!({"sessionId":"child-session"});
    let setup = if archived {
        setup
            .expect_request("close", "session/close", parent.clone())
            .respond("close", json!({}))
    } else {
        setup
    };
    setup.expect_recorded_request("fork","session/fork",parent,path)
        .respond("fork", child.clone())
        .expect_recorded_request("load","session/load",child.clone(),path)
        .respond("load",json!({"modes":{"currentModeId":"bypassPermissions","availableModes":[
            {"id":"bypassPermissions","name":"Full access"},{"id":"acceptEdits","name":"Accept edits"}
        ]}}))
        .expect_recorded_request("bound","session/set_mode",json!({"sessionId":"child-session","modeId":"acceptEdits"}),path)
        .respond("bound",json!({}))
        .expect_recorded_request("prompt","session/prompt",child,path)
        .respond("prompt",json!({"stopReason":"end_turn"}))
}

pub(super) fn assert_bounded_before_prompt(path: &Path) {
    let wire = frames(path);
    let methods: Vec<_> = wire
        .iter()
        .map(|frame| frame["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        [
            "session/new",
            "session/fork",
            "session/load",
            "session/set_mode",
            "session/prompt"
        ]
    );
    assert_eq!(wire[3]["params"]["modeId"], "acceptEdits");
}
