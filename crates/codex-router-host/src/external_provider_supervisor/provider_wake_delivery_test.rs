#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use collaboration_protocol::{MAX_PUSH_LINE_BYTES, RouterLink};
use provider_session_machines::session_turn_machine::TurnId;
use std::future::ready;
use switchboard_coordination_ports::wake_tools::{WakeOperationFuture, WakeToolRefusal};
use switchboard_message_system::wake_tool_port::{LocalSessionCentralProof, SessionSecret};

const MACHINE: &str = "019a0000-0000-7000-8000-000000000010";
const GENERATION: &str = "019a0000-0000-7000-8000-000000000011";
const OTHER: &str = "019a0000-0000-7000-8000-000000000012";

#[derive(Clone, Copy)]
enum Proof {
    Issued(&'static str),
    None,
    Unavailable,
}

impl LocalSessionProofProvider for Proof {
    fn proof_for<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        assert_eq!(caller.address().session_id.as_str(), "managed");
        Box::pin(ready(match self {
            Self::Issued(id) => Ok(Some(LocalSessionCentralProof {
                organization_id: MACHINE.to_owned().try_into().unwrap(),
                central_session_id: id.parse().unwrap(),
                secret: SessionSecret::from_bytes(&[12; 32]),
            })),
            Self::None => Ok(None),
            Self::Unavailable => Err(WakeToolRefusal::TransportUnavailable),
        }))
    }
}

fn wake_request(text: &str) -> WakeDeliveryRequest {
    WakeDeliveryRequest {
        message_id: "019a0000-0000-7000-8000-000000000013".parse().unwrap(),
        wake_id: "019a0000-0000-7000-8000-000000000014".parse().unwrap(),
        target: workspace_ids::SessionRef {
            machine_id: MACHINE.parse().unwrap(),
            session_id: "managed".parse().unwrap(),
        },
        text: text.to_owned().try_into().unwrap(),
        delivery: MessageDelivery::Auto,
        generation_guard: Some(GENERATION.parse().unwrap()),
    }
}

#[test]
fn renders_short_wake_with_the_exact_link_and_escaped_fields() {
    let request = wake_request("Read \"latest\"");
    let machine = "Build · Mac".to_owned().try_into().unwrap();
    let rendered = render_wake_notice(&request.target.machine_id, &machine, &request).unwrap();
    let link = assert_wake_line(&request, &rendered);
    assert_eq!(
        rendered,
        format!("⏰ Router wake @Build \\u{{b7}} Mac · \"Read \\\"latest\\\"\" · {link}")
    );
}

#[test]
fn occurrences_of_one_wake_use_distinct_message_links() {
    let request = wake_request("Same wake");
    let mut repeated = request.clone();
    repeated.message_id = "019a0000-0000-7000-8000-000000000015".parse().unwrap();
    let label = "Build Mac".to_owned().try_into().unwrap();
    let first = render_wake_notice(&request.target.machine_id, &label, &request).unwrap();
    let second = render_wake_notice(&repeated.target.machine_id, &label, &repeated).unwrap();
    assert_eq!(request.wake_id, repeated.wake_id);
    assert_ne!(
        assert_wake_line(&request, &first),
        assert_wake_line(&repeated, &second)
    );
}

#[test]
fn a_long_wake_keeps_the_expansion_suffix_and_counts_omitted_scalars() {
    let request = wake_request(&"🛰".repeat(105));
    let machine = "Build Mac".to_owned().try_into().unwrap();
    let rendered = render_wake_notice(&request.target.machine_id, &machine, &request).unwrap();
    let link = assert_wake_line(&request, &rendered);
    assert!(rendered.ends_with(&format!("…\" (+5) 📖 Load full message → {link}")));
    assert!(rendered.contains(&"🛰".repeat(100)));
}

#[test]
fn the_machine_label_yields_before_a_full_escaped_preview() {
    let request = wake_request(&"·".repeat(105));
    let machine = "🛰".repeat(120).try_into().unwrap();
    let rendered = render_wake_notice(&request.target.machine_id, &machine, &request).unwrap();
    let link = assert_wake_line(&request, &rendered);
    assert_eq!(rendered.matches("\\u{b7}").count(), 100);
    assert!(rendered.ends_with(&format!("…\" (+5) 📖 Load full message → {link}")));
    assert!(rendered.split_once(" · ").unwrap().0.ends_with('…'));
}

#[test]
fn trimming_a_long_machine_label_preserves_the_unclipped_short_body() {
    let short = "🛰".repeat(70);
    let request = wake_request(&short);
    let label = "·".repeat(120).try_into().unwrap();
    let rendered = render_wake_notice(&request.target.machine_id, &label, &request).unwrap();
    let link = assert_wake_line(&request, &rendered);
    let (label, preview) = rendered.split_once(" · ").unwrap();
    assert!(label.ends_with('…'));
    assert!(label.matches("\\u{b7}").count() < 120);
    assert_eq!(preview, format!("\"{short}\" · {link}"));
}

fn assert_wake_line(request: &WakeDeliveryRequest, rendered: &str) -> RouterLink {
    use collaboration_protocol::{ParsedPushLine, PushKind, parse_push_line};
    let link =
        RouterLink::parse(&format!("router://{MACHINE}/push/{}", request.message_id)).unwrap();
    assert!(rendered.len() <= MAX_PUSH_LINE_BYTES);
    assert_eq!(
        parse_push_line(rendered),
        Some(ParsedPushLine {
            kind: PushKind::Wake,
            link: link.clone()
        })
    );
    link
}

#[tokio::test]
async fn guarded_wakes_require_the_current_central_session_and_distinguish_unavailability() {
    let machine = MACHINE.parse().unwrap();
    let mut request = wake_request("check the job");
    let unknown = Err(WakeHandoverOutcome::Refused(MessageRefusal::UnknownSession));
    for (proof, expected) in [
        (Proof::Issued(GENERATION), Ok(())),
        (Proof::Issued(OTHER), unknown),
        (Proof::None, unknown),
        (Proof::Unavailable, Err(WakeHandoverOutcome::Deferred)),
    ] {
        assert_eq!(check_generation(&machine, &proof, &request).await, expected);
    }
    request.generation_guard = None;
    assert_eq!(
        check_generation(&machine, &Proof::Unavailable, &request).await,
        Ok(())
    );
    assert_eq!(
        check_generation(&OTHER.parse().unwrap(), &Proof::None, &request).await,
        unknown
    );
}

#[test]
fn idle_and_running_modes_never_enter_the_provider_queue() {
    let turn = TurnId(uuid::Uuid::parse_str(GENERATION).unwrap());
    for mode in [MessageDelivery::Auto, MessageDelivery::Queue] {
        assert!(matches!(
            plan_placement(SessionTurn::Idle, mode),
            Ok(NoticePlacement::Direct)
        ));
    }
    assert!(matches!(
        plan_placement(SessionTurn::Idle, MessageDelivery::Steer),
        Err(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer))
    ));
    assert!(matches!(
        plan_placement(SessionTurn::Running { turn }, MessageDelivery::Queue),
        Err(WakeHandoverOutcome::Deferred)
    ));
    for mode in [MessageDelivery::Auto, MessageDelivery::Steer] {
        assert!(
            matches!(plan_placement(SessionTurn::Running { turn }, mode), Ok(NoticePlacement::Steer(selected)) if selected == turn)
        );
        assert!(matches!(
            plan_placement(SessionTurn::Cancelling { turn }, mode),
            Err(WakeHandoverOutcome::Deferred)
        ));
    }
}

#[test]
fn only_a_harness_acceptance_produces_a_final_positive_outcome() {
    let at = "2026-11-23T02:00:00Z".parse().unwrap();
    for acceptance in [
        InputAcceptance::Started,
        InputAcceptance::ProviderStarted,
        InputAcceptance::Steered {
            joined_operation: None,
        },
    ] {
        assert_eq!(
            handover_outcome(MessageDelivery::Auto, Ok(&acceptance), at),
            Ok(WakeHandoverOutcome::Accepted { accepted_at: at })
        );
    }
    for acceptance in [InputAcceptance::Queued, InputAcceptance::Unknown] {
        assert_eq!(
            handover_outcome(MessageDelivery::Auto, Ok(&acceptance), at),
            Err(WakeHandoverUncertain)
        );
    }
    for reason in [
        RevokeReason::ProviderSteerRefused,
        RevokeReason::ProviderSteerNeedsPrompt,
    ] {
        let refused = InputAcceptance::Unsent {
            reason: Some(reason),
        };
        assert_eq!(
            handover_outcome(MessageDelivery::Steer, Ok(&refused), at),
            Ok(WakeHandoverOutcome::Refused(MessageRefusal::CannotSteer))
        );
        assert_eq!(
            handover_outcome(MessageDelivery::Auto, Ok(&refused), at),
            Ok(WakeHandoverOutcome::Deferred)
        );
    }
}

#[test]
fn a_failure_retries_only_when_the_provider_operation_had_no_effect() {
    let accepted_at = "2026-11-23T02:00:00Z".parse().unwrap();
    let mut failure = crate::external_provider_supervisor::failure(
        ConversationOperationFailureKind::Unavailable,
        collaboration_protocol::ConversationOperationFailureStage::Dispatch,
        ProviderOperationEffect::None,
        "fixture refusal",
        OTHER.to_owned().try_into().unwrap(),
        None,
    );
    assert_eq!(
        handover_outcome(MessageDelivery::Steer, Err(&failure), accepted_at),
        Ok(WakeHandoverOutcome::Deferred)
    );
    for effect in [
        ProviderOperationEffect::Applied,
        ProviderOperationEffect::Unknown,
    ] {
        failure.effect = effect;
        assert_eq!(
            handover_outcome(MessageDelivery::Steer, Err(&failure), accepted_at),
            Err(WakeHandoverUncertain)
        );
    }
}
