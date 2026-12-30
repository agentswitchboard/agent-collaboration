use super::*;
// Each row keeps the recording's position, event kind, turn and item relationships.
// The fixture replaces private references, identities, content, times and digests.
type Recorded = (u64, String, SessionLogEventPayload);

fn expected_turn(previous: Option<String>, payload: &SessionLogEventPayload) -> Option<String> {
    use SessionLogEventPayload as Saved;
    match payload {
        Saved::TurnStarted { turn_id } => Some(turn_id.as_str().to_owned()),
        Saved::TurnEnded { turn_id, .. } | Saved::TurnInterrupted { turn_id } => {
            assert_eq!(previous.as_deref(), Some(turn_id.as_str()));
            None
        }
        _ => previous,
    }
}

async fn recorded_event(
    stream: &mut ReadFollow,
    row: &Recorded,
    ordinal: u32,
    open: &mut Option<String>,
) {
    use SessionLogEventPayload as Saved;
    use serde_json::json;
    let FollowFrame::Event {
        ordinal: received,
        position: SessionPosition::SavedHistory { event, .. },
        record,
    } = next(stream).await
    else {
        panic!("missing saved event {}", row.0)
    };
    assert_eq!(u32::from(received), ordinal);
    assert_eq!(event.get(), row.0);
    assert!(record.request_id.is_empty());
    let expected = match &row.2 {
        Saved::TurnStarted { turn_id } => {
            json!({"kind":"turnChanged","state":"running","turnId":turn_id})
        }
        Saved::TurnEnded { turn_id, .. } => {
            json!({"kind":"turnChanged","state":"ended","turnId":turn_id})
        }
        Saved::ApprovalWaitOpened { turn_id, .. } | Saved::ApprovalWaitClosed { turn_id, .. } => {
            json!({"kind":"approvalsChanged","turnId":turn_id})
        }
        Saved::Command { .. } => json!({"kind":"receiptStep"}),
        Saved::TitleChanged { title } => json!({"kind":"titleChanged","title":title}),
        item => json!({"kind":"item","item":item.item().expect("recorded item")}),
    };
    assert_eq!(
        serde_json::to_value(&record.payload).expect("payload"),
        expected,
        "event {}",
        row.0
    );
    if let SessionEventPayload::TurnChanged { turn_id, state, .. } = record.payload {
        *open = match state {
            switchboard_session_payloads::TurnState::Running => Some(turn_id.as_str().to_owned()),
            _ => {
                assert_eq!(open.as_deref(), Some(turn_id.as_str()));
                None
            }
        };
    }
}

async fn recording_schedule(case: &hegel::TestCase, reached: &mut [usize; 183]) {
    use crate::support::{limit, person, ticket_reader, workspace};
    use hegel::generators as gs;
    use switchboard_session_calls::{FollowRequest, ReadContractVersion};
    use switchboard_session_ports::SessionReadPort;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("recorded", Some(&shared), true).await;
    let reader = ticket_reader(person(2), &[&shared]);
    let initial = body_of(newest_page(&rig.connect(), &reader, &session, 1).await);
    assert_eq!(initial.as_of.get(), 0);
    assert!(initial.open_turn_id.is_none());
    let history = initial.history_id;
    let after_page = |n: u64| FollowStart::AfterPage {
        history_id: history.clone(),
        as_of: n.into(),
    };
    let follow = async |start, read_version| {
        rig.connect()
            .follow(
                &reader,
                FollowRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    start,
                    read_version,
                    max_bytes: limit(1 << 20),
                },
            )
            .await
    };
    let mut v1 = follow(after_page(0), ReadContractVersion::V1).await;
    let mut live = follow(after_page(0), ReadContractVersion::V2).await;
    let mut rows: Vec<Recorded> =
        serde_json::from_str(include_str!("../claude_follow.json")).expect("recording");
    assert_eq!(rows.len(), 182);
    rows.push((
        183,
        String::new(),
        SessionLogEventPayload::TitleChanged {
            title: "sentinel".into(),
        },
    ));
    let mut turns = vec![None];
    let mut current = None;
    let mut old_ordinal = 0;
    for row in &rows {
        let mut event = rig.writer.new_event(row.2.clone());
        event.request_id.clone_from(&row.1);
        event.context.router_run_id = Some(crate::support::RUN.to_owned());
        let commit = rig
            .writer
            .commit_events(session.key.clone(), None, vec![event])
            .await
            .expect("save");
        assert_eq!(commit.durable_end(), Some(row.0));
        let expected = expected_turn(turns.last().expect("previous").clone(), &row.2);
        recorded_event(
            &mut live,
            row,
            u32::try_from(row.0).expect("ordinal"),
            &mut current,
        )
        .await;
        assert_eq!(current, expected);
        let page = body_of(newest_page(&rig.connect(), &reader, &session, 1).await);
        assert_eq!(page.as_of.get(), row.0);
        assert_eq!(
            page.open_turn_id.as_ref().map(|t| t.as_str()),
            expected.as_deref()
        );
        turns.push(expected);
        // Freeze the former v1 bytes independently of the new event projection.
        let payload = if let Some(item) = row.2.item() {
            format!(
                r#"{{"kind":"item","item":{}}}"#,
                serde_json::to_string(item).expect("item")
            )
        } else if row.2.is_receipt() {
            r#"{"kind":"receiptStep"}"#.to_owned()
        } else if row.0 == 183 {
            r#"{"kind":"titleChanged","title":"sentinel"}"#.to_owned()
        } else {
            continue;
        };
        old_ordinal += 1;
        let frozen = format!(
            r#"{{"kind":"event","ordinal":{old_ordinal},"position":{{"kind":"savedHistory","historyId":"{}","event":"{}"}},"record":{{"formatVersion":1,"encoding":"plainJson","requestId":"","payload":{payload}}}}}"#,
            history.as_str(),
            row.0
        );
        assert_eq!(
            serde_json::to_vec(&next(&mut v1).await).expect("v1"),
            frozen.as_bytes()
        );
    }
    assert_eq!(old_ordinal, 157);
    assert!(current.is_none());
    let rotation = usize::from(case.draw(gs::integers::<u8>().max_value(182)));
    for index in 0..183 {
        let cut = (index + rotation) % 183;
        let n = u64::try_from(cut).expect("position");
        let resume = if case.draw(gs::booleans()) {
            after_page(n)
        } else {
            FollowStart::AfterPosition {
                position: SessionPosition::SavedHistory {
                    history_id: history.clone(),
                    event: n.into(),
                },
            }
        };
        let mut replay = follow(resume, ReadContractVersion::V2).await;
        let mut baseline = follow(
            FollowStart::BaselineAsOf {
                as_of: Some(n.into()),
            },
            ReadContractVersion::V2,
        )
        .await;
        let FollowFrame::Baseline {
            as_of,
            open_turn_id,
            history_id,
            ..
        } = next(&mut baseline).await
        else {
            panic!("baseline at {cut}")
        };
        assert_eq!(history_id, history);
        assert_eq!(as_of.get(), n);
        let mut from_baseline = open_turn_id.map(|id| id.as_str().to_owned());
        let mut resumed = turns[cut].clone();
        assert_eq!(from_baseline, resumed, "at {cut}");
        for row in &rows[cut..] {
            let ordinal = u32::try_from(row.0 - n).expect("ordinal");
            recorded_event(&mut replay, row, ordinal, &mut resumed).await;
            recorded_event(&mut baseline, row, ordinal + 1, &mut from_baseline).await;
            let saved = &turns[usize::try_from(row.0).expect("index")];
            assert_eq!(&from_baseline, saved);
            assert_eq!(&resumed, saved);
        }
        reached[cut] += 1;
    }
}

#[test]
fn generated_reconnects_cover_every_position_of_the_claude_recording() {
    let mut reached = [0; 183];
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    hegel::Hegel::new(|case| runtime.block_on(Box::pin(recording_schedule(&case, &mut reached))))
        .settings(hegel::Settings::new().test_cases(2).seed(Some(1388)))
        .run();
    assert!(reached.iter().all(|count| *count >= 2));
    eprintln!(
        "checked 183 cuts including zero, minimum schedules per cut {:?}",
        reached.iter().min()
    );
}
