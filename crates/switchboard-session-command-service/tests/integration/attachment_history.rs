//! The real forced log and stage service, with the agent recording its handover.
use crate::d41_r75_recording_behind::{lock_the_file, unlock_the_file};
use crate::support::command_rig::{
    Rig, TestSession, count_rows, driver, interrupt, person, turn, version, workspace,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, CommandAction as Action, CommandEnding as End,
    CommandResponse, FinalizeStageRequest, PromptPart, PromptSettings, PulledBackPart, QueueChange,
    ReadContractVersion as Version, StageResponse, StagedVerb,
};
use switchboard_session_command_service::sha256_hex;
use switchboard_session_payloads::{AttachmentId, CommandRefusalCode as Code};
use switchboard_session_ports::{SessionCommandPort, VerifiedReadPrincipal};

const RAW: &[u8] = b"\x89PNG\r\n\x1a\n\0\xff";

async fn upload(rig: &Rig, s: &TestSession, sender: &VerifiedReadPrincipal) -> AttachmentId {
    let piece = STANDARD.encode(RAW);
    let mut begin = BeginStageRequest {
        address: s.address.clone(),
        read_version: Version::V2,
        request_id: rig.new_request_id(),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: rig.now_ms() + 3600000,
        verb: StagedVerb::Attachment,
        settings: PromptSettings::unchanged(),
        attachments: vec![],
        encoded_len: u64::try_from(piece.len())
            .expect("size")
            .try_into()
            .expect("positive"),
        sha256_hex: sha256_hex(piece.as_bytes()),
        media_type: "image/png".into(),
        name: "image.png".into(),
        is_text: false,
    };
    let StageResponse::Staging { stage_id, .. } =
        rig.service.begin_stage(sender, begin.clone()).await
    else {
        panic!("begin")
    };
    let append = AppendStagePieceRequest {
        address: s.address.clone(),
        read_version: Version::V2,
        stage_id: stage_id.clone(),
        offset: 0,
        piece,
    };
    assert!(matches!(
        rig.service.append_stage_piece(sender, append).await,
        StageResponse::Staging { .. }
    ));
    let reply = rig
        .service
        .finalize_stage(
            sender,
            FinalizeStageRequest {
                address: s.address.clone(),
                read_version: Version::V2,
                stage_id,
            },
        )
        .await;
    let CommandResponse::AttachmentStored {
        attachment_id,
        bytes,
        expires_at_ms,
    } = reply
    else {
        panic!("finalize {reply:?}")
    };
    assert_eq!(bytes, 10);
    assert_eq!(expires_at_ms, rig.now_ms() + 600000);
    assert_eq!(
        rig.service.begin_stage(sender, begin.clone()).await,
        StageResponse::AttachmentStored {
            attachment_id: attachment_id.clone(),
            bytes,
            expires_at_ms
        }
    );
    begin.sha256_hex = sha256_hex(b"different");
    assert!(matches!(
        rig.service.begin_stage(sender, begin).await,
        StageResponse::Command {
            response: CommandResponse::Answered {
                ending: End::Refused {
                    reason: Code::RequestIdConflict,
                    ..
                },
                ..
            }
        }
    ));
    attachment_id
}

fn action(id: &AttachmentId, queue: bool) -> Action {
    let parts = vec![
        PromptPart::Attachment {
            attachment_id: id.clone(),
        },
        PromptPart::Text {
            text: "hello".into(),
        },
    ];
    let settings = PromptSettings::unchanged();
    if queue {
        Action::QueuePrompt { parts, settings }
    } else {
        Action::AutoPrompt { parts, settings }
    }
}

async fn history(branch: u8) {
    let mut rig = Rig::open().await;
    let w = workspace(1);
    let s = rig.add_session("image", Some(&w)).await;
    let sender = driver(person(1), &w);
    let id = upload(&rig, &s, &sender).await;
    let wrong = rig.command(&s, &rig.new_request_id(), action(&id, false));
    assert!(matches!(
        rig.ending(&driver(person(2), &w), wrong).await,
        End::Refused { .. }
    ));
    assert_eq!(rig.event_rows().await, 0);
    if branch == 0 {
        rig.clock
            .advance(std::time::Duration::from_secs(600))
            .expect("advance");
        rig = rig.restart().await;
    } else if branch == 1 {
        let request = rig.new_request_id();
        let outcome = rig
            .ending(&sender, rig.command(&s, &request, action(&id, false)))
            .await;
        assert!(matches!(outcome, End::Started { .. }), "{outcome:?}");
        let prompt = rig.agent.prompt_for(&request).expect("agent");
        assert_eq!(prompt.text, "hello");
        let [image] = prompt.attachments.as_slice() else {
            panic!("missing image")
        };
        assert_eq!(STANDARD.decode(&image.encoded).expect("base64"), RAW);
        assert!(
            prompt
                .user_message
                .text
                .text()
                .contains("[image: image.png, 10 bytes]")
        );
    } else {
        let running = turn("working");
        rig.agent.begin_turn(running.clone());
        let request = rig.new_request_id();
        let ask = rig.command(&s, &request, action(&id, true));
        if branch == 2 {
            let lock = lock_the_file(&rig).await;
            assert!(matches!(
                rig.ending(&sender, ask.clone()).await,
                End::Refused {
                    reason: Code::RecordingBehind,
                    ..
                }
            ));
            unlock_the_file(lock).await;
            assert_eq!(
                count_rows(
                    &rig.path,
                    "SELECT COUNT(*) FROM session_attachments WHERE claimed_by_request_id IS NULL"
                )
                .await,
                1
            );
            rig = rig.restart().await;
        }
        let outcome = rig.ending(&sender, ask).await;
        assert!(matches!(outcome, End::Queued { .. }), "{outcome:?}");
        assert_eq!(count_rows(&rig.path,"SELECT COUNT(*) FROM session_attachments WHERE claimed_by_request_id IS NOT NULL AND expires_at_ms IS NULL").await,1);
        if branch == 3 {
            rig = rig.restart().await;
        }
        if branch == 4 {
            let stop = rig.command(&s, &rig.new_request_id(), interrupt(&running));
            assert!(matches!(
                rig.ending(&sender, stop).await,
                End::StopRequested { .. }
            ));
        }
        let waiting = rig.waiting(&s).await;
        let [entry] = waiting.as_slice() else {
            panic!("queue")
        };
        let expected_version = version(entry.version);
        let change = match branch {
            5 => Action::PullBackQueued {
                target_request_id: request,
                expected_version,
            },
            6 => Action::ArchiveSession,
            _ => Action::DeleteQueued {
                target_request_id: request,
                expected_version,
            },
        };
        let outcome = rig
            .ending(&sender, rig.command(&s, &rig.new_request_id(), change))
            .await;
        if branch == 5 {
            let End::QueueChanged {
                change: QueueChange::PulledBack { parts },
                ..
            } = outcome
            else {
                panic!("handback")
            };
            assert!(
                matches!(parts.last(),Some(PulledBackPart::Attachment{attachment_id,bytes:10,..}) if attachment_id==&id)
            );
            assert_eq!(
                count_rows(
                    &rig.path,
                    "SELECT COUNT(*) FROM session_attachments WHERE claimed_by_request_id IS NULL"
                )
                .await,
                1
            );
            rig.clock
                .advance(std::time::Duration::from_secs(600))
                .expect("advance");
            rig = rig.restart().await;
        } else {
            assert!(
                matches!(
                    outcome,
                    End::QueueChanged {
                        change: QueueChange::Deleted,
                        ..
                    } | End::Archived { .. }
                ),
                "{outcome:?}"
            );
        }
    }
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
        0
    );
    rig.close().await;
}

#[test]
fn generated_attachment_histories() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut counts = std::collections::BTreeMap::new();
    hegel::Hegel::new(|case| {
        let branch = case.draw(hegel::generators::integers::<u8>().max_value(6));
        runtime.block_on(Box::pin(history(branch)));
        *counts.entry(branch).or_insert(0) += 1;
    })
    .settings(hegel::Settings::new().test_cases(28).seed(Some(1382)))
    .run();
    eprintln!("attachment history counts {counts:?}");
    for branch in 0..=6 {
        assert!(counts.get(&branch).is_some_and(|n| *n >= 1));
    }
}
