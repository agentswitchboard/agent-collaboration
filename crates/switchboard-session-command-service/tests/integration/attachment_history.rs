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

fn begin_image(rig: &Rig, s: &TestSession) -> BeginStageRequest {
    let piece = STANDARD.encode(RAW);
    BeginStageRequest {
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
    }
}

async fn upload(rig: &Rig, s: &TestSession, sender: &VerifiedReadPrincipal) -> AttachmentId {
    upload_bytes(rig, s, sender, RAW).await
}
async fn transfer_stage(
    rig: &Rig,
    s: &TestSession,
    sender: &VerifiedReadPrincipal,
    begin: BeginStageRequest,
    body: &str,
) -> CommandResponse {
    let StageResponse::Staging { stage_id, .. } = rig.service.begin_stage(sender, begin).await
    else {
        panic!("begin")
    };
    let mut offset = 0;
    for chunk in body
        .as_bytes()
        .chunks(switchboard_session_calls::STAGE_PIECE_MAX_BYTES)
    {
        let append = AppendStagePieceRequest {
            address: s.address.clone(),
            read_version: Version::V2,
            stage_id: stage_id.clone(),
            offset,
            piece: std::str::from_utf8(chunk).expect("ASCII piece").to_owned(),
        };
        offset += u64::try_from(chunk.len()).expect("piece");
        let reply = rig.service.append_stage_piece(sender, append).await;
        assert!(
            matches!(reply, StageResponse::Staging { received_bytes, .. } if received_bytes == offset),
            "{reply:?}"
        );
    }
    rig.service
        .finalize_stage(
            sender,
            FinalizeStageRequest {
                address: s.address.clone(),
                read_version: Version::V2,
                stage_id,
            },
        )
        .await
}

pub(crate) async fn upload_bytes(
    rig: &Rig,
    s: &TestSession,
    sender: &VerifiedReadPrincipal,
    raw: &[u8],
) -> AttachmentId {
    let piece = STANDARD.encode(raw);
    let mut begin = begin_image(rig, s);
    begin.encoded_len = u64::try_from(piece.len())
        .expect("size")
        .try_into()
        .expect("positive");
    begin.sha256_hex = sha256_hex(piece.as_bytes());
    if raw.starts_with(b"%PDF-") {
        begin.media_type = "application/pdf".into();
        begin.name = "book.pdf".into();
    }
    let reply = transfer_stage(rig, s, sender, begin.clone(), &piece).await;
    let CommandResponse::AttachmentStored {
        attachment_id,
        bytes,
        expires_at_ms,
    } = reply
    else {
        panic!("finalize {reply:?}")
    };
    assert_eq!(bytes, u64::try_from(raw.len()).expect("file length"));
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

pub(crate) fn action(id: &AttachmentId, queue: bool) -> Action {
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
                .contains("[image: image.png, 1 KB]")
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

#[tokio::test]
async fn fixed_attachment_histories() {
    for branch in 0..=6 {
        Box::pin(history(branch)).await;
    }
}
#[path = "attachment_sequence.rs"]
mod sequence;

#[tokio::test]
async fn revocation_after_restore_prevents_opening_an_upload_stage() {
    use crate::support::made_up_agent::CallHold;
    use switchboard_session_command_service::RestoreOutcome;
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("revoked-upload", Some(&w)).await;
    let sender = driver(person(1), &w);
    rig.agent.set_loaded(false);
    rig.agent.set_restore(RestoreOutcome::Restored);
    let hold = std::sync::Arc::new(CallHold::default());
    *rig.agent
        .attachment_limits_hold
        .lock()
        .expect("limits hold") = Some(hold.clone());
    let manifest = begin_image(&rig, &session);
    {
        let begin = rig.service.begin_stage(&sender, manifest);
        tokio::pin!(begin);
        tokio::select! {
            () = hold.arrived() => {},
            reply = &mut begin => panic!("answered before limits {reply:?}"),
        }
        assert_eq!(rig.agent.call_count(), 1, "restore must have finished");
        rig.gate.advance_workspace_auth_epoch(&person(1), &w, 2);
        hold.release();
        assert!(matches!(
            begin.await,
            StageResponse::Command {
                response: CommandResponse::Refused
            }
        ));
    }
    assert_eq!(rig.agent.call_count(), 1);
    rig.close().await;
}

#[tokio::test]
async fn only_new_authorized_uploads_restore_history() {
    use crate::support::command_rig::reader;
    use switchboard_session_command_service::RestoreOutcome;
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("cold", Some(&w)).await;
    let sender = driver(person(1), &w);
    rig.agent.set_loaded(false);
    rig.agent
        .set_restore(RestoreOutcome::NotExact { detail: None });
    let manifest = begin_image(&rig, &session);
    let mut old = manifest.clone();
    old.read_version = Version::V1;
    let denied = rig
        .service
        .begin_stage(&reader(person(1), &w), manifest.clone())
        .await;
    assert!(matches!(
        denied,
        StageResponse::Command {
            response: CommandResponse::Refused
        }
    ));
    assert!(matches!(
        rig.service.begin_stage(&sender, old).await,
        StageResponse::Command { .. }
    ));
    assert_eq!(rig.agent.call_count(), 0);
    let failed = rig.service.begin_stage(&sender, manifest.clone()).await;
    assert!(
        matches!(
            failed,
            StageResponse::Command {
                response: CommandResponse::Answered {
                    ending: End::Refused {
                        reason: Code::HistoryNotRestored,
                        ..
                    },
                    ..
                }
            }
        ),
        "{failed:?}"
    );
    assert_eq!(rig.agent.call_count(), 1);
    rig.agent.set_restore(RestoreOutcome::Restored);
    let StageResponse::Staging { stage_id, .. } =
        rig.service.begin_stage(&sender, manifest.clone()).await
    else {
        panic!("restore")
    };
    assert_eq!(rig.agent.call_count(), 2);
    rig.agent.set_loaded(false);
    assert!(
        matches!(rig.service.begin_stage(&sender,manifest.clone()).await,StageResponse::Staging{stage_id:again,..} if again==stage_id)
    );
    assert_eq!(rig.agent.call_count(), 2);
    rig.agent.set_loaded(true);
    let address = session.address.clone();
    let read_version = Version::V2;
    let piece = STANDARD.encode(RAW);
    rig.service
        .append_stage_piece(
            &sender,
            AppendStagePieceRequest {
                stage_id: stage_id.clone(),
                address: address.clone(),
                read_version,
                offset: 0,
                piece,
            },
        )
        .await;
    let stored = rig
        .service
        .finalize_stage(
            &sender,
            FinalizeStageRequest {
                stage_id,
                address,
                read_version,
            },
        )
        .await;
    let CommandResponse::AttachmentStored { attachment_id, .. } = stored else {
        panic!("stored")
    };
    rig.agent.set_loaded(false);
    let answer = rig.service.begin_stage(&sender, manifest).await;
    assert!(
        matches!(answer,StageResponse::AttachmentStored{attachment_id:id,..} if id==attachment_id)
    );
    assert_eq!(rig.agent.call_count(), 2);
}

#[tokio::test]
async fn queued_files_wait_for_the_agent_but_unsupported_files_are_held() {
    use switchboard_session_payloads::{WaitingReason as Why, session_client::AttachmentLimits};
    let limits = |max_bytes| AttachmentLimits {
        media_types: vec!["image/png".into()],
        max_bytes,
        max_count: 32,
        measured: false,
    };
    for (loaded, report, expected) in [
        (false, Some(limits(100)), Why::AgentGone),
        (true, None, Why::AgentGone),
        (true, Some(limits(9)), Why::ContentUnsupported),
        (
            true,
            Some(AttachmentLimits {
                media_types: Vec::new(),
                ..limits(100)
            }),
            Why::ContentUnsupported,
        ),
    ] {
        let rig = Rig::open().await;
        let w = workspace(1);
        let session = rig.add_session("waiting", Some(&w)).await;
        let sender = driver(person(1), &w);
        let id = upload(&rig, &session, &sender).await;
        rig.agent.begin_turn(turn("running"));
        let request = rig.new_request_id();
        assert!(matches!(
            rig.ending(&sender, rig.command(&session, &request, action(&id, true)))
                .await,
            End::Queued { .. }
        ));
        rig.agent.set_loaded(loaded);
        rig.agent.set_attachment_limits(report);
        rig.end_turn(&session).await;
        let waiting = rig.waiting(&session).await;
        let [entry] = waiting.as_slice() else {
            panic!("queue lost")
        };
        assert_eq!(entry.hold_reason, Some(expected));
        assert_eq!(rig.agent.prompt_calls_for(&request), 0);
        assert_eq!(entry.cannot_be_sent(), expected == Why::ContentUnsupported);
        if expected == Why::AgentGone {
            rig.agent.set_attachment_limits(Some(limits(100)));
            rig.ending(
                &sender,
                rig.command(&session, &rig.new_request_id(), Action::ResumeQueue),
            )
            .await;
            assert!(rig.waiting(&session).await.is_empty());
            assert_eq!(rig.agent.prompt_calls_for(&request), 1);
        }
        rig.close().await;
    }
}

#[tokio::test]
async fn resume_after_restart_restores_and_delivers_the_original_file_once() {
    use crate::support::made_up_agent::AgentCall;
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("restored", Some(&w)).await;
    let sender = driver(person(1), &w);
    let id = upload(&rig, &session, &sender).await;
    let request = rig.new_request_id();
    rig.agent.begin_turn(turn("working"));
    let queued = rig
        .ending(&sender, rig.command(&session, &request, action(&id, true)))
        .await;
    assert!(matches!(queued, End::Queued { .. }));
    let rig = rig.restart().await;
    rig.agent.end_turn().expect("old turn");
    rig.agent.set_loaded(false);
    let waiting = rig.waiting(&session).await;
    assert!(
        matches!(waiting.as_slice(),[entry] if entry.hold_reason==Some(switchboard_session_payloads::WaitingReason::Restarted))
    );
    let resume = rig.command(&session, &rig.new_request_id(), Action::ResumeQueue);
    let answer = rig.ending(&sender, resume.clone()).await;
    assert!(matches!(
        answer,
        End::QueueChanged {
            change: QueueChange::Resumed,
            ..
        }
    ));
    assert_eq!(answer, rig.ending(&sender, resume).await);
    assert!(matches!(
        rig.agent.calls().first(),
        Some(AgentCall::Restore)
    ));
    assert_eq!(rig.agent.prompt_calls_for(&request), 1);
    let sent = rig.agent.prompt_for(&request).expect("placed");
    let [image] = sent.attachments.as_slice() else {
        panic!("missing file")
    };
    assert_eq!(image.id, id);
    assert_eq!(STANDARD.decode(&image.encoded).expect("bytes"), RAW);
    assert!(rig.waiting(&session).await.is_empty());
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
        0
    );
    rig.close().await;
}

#[tokio::test]
async fn immediate_files_survive_only_until_handover_or_restart_after_a_failed_save() {
    use crate::support::made_up_agent::{CallHold, Placement};
    for placement in [
        Placement::Lost,
        Placement::Refuse(Code::ContentUnsupported),
        Placement::Place,
    ] {
        let rig = Rig::open().await;
        let w = workspace(1);
        let s = rig.add_session("lost", Some(&w)).await;
        let sender = driver(person(1), &w);
        let id = upload(&rig, &s, &sender).await;
        let ask = rig.command(&s, &rig.new_request_id(), action(&id, false));
        rig.agent.answer_next([placement]);
        let hold = std::sync::Arc::new(CallHold::default());
        *rig.agent.placement_hold.lock().expect("hold") = Some(hold.clone());
        let result = {
            let delivery = rig.ending(&sender, ask);
            tokio::pin!(delivery);
            tokio::select! {
                ()=hold.arrived()=>{},
                reply=&mut delivery=>panic!("early answer {reply:?}"),
            }
            assert_eq!(count_rows(&rig.path,"SELECT COUNT(*) FROM session_attachments WHERE claimed_by_request_id IS NOT NULL").await,1);
            let lock = if placement == Placement::Lost {
                None
            } else {
                Some(lock_the_file(&rig).await)
            };
            hold.release();
            let answer = delivery.await;
            if let Some(lock) = lock {
                unlock_the_file(lock).await;
            }
            answer
        };
        assert!(
            matches!(
                result,
                End::MayHaveHappened { .. }
                    | End::Refused {
                        event_number: None,
                        ..
                    }
            ),
            "{result:?}"
        );
        assert_eq!(
            count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
            i64::from(placement != Placement::Lost)
        );
        let rig = rig.restart().await;
        assert_eq!(
            count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
            0
        );
        rig.close().await;
    }
}

#[tokio::test]
async fn uncertain_queue_handover_keeps_bytes_until_explicit_removal() {
    use crate::support::made_up_agent::Placement;
    let rig = Rig::open().await;
    let w = workspace(1);
    let s = rig.add_session("waiting", Some(&w)).await;
    let sender = driver(person(1), &w);
    let id = upload(&rig, &s, &sender).await;
    rig.agent.begin_turn(turn("busy"));
    let request = rig.new_request_id();
    let queued = rig
        .ending(&sender, rig.command(&s, &request, action(&id, true)))
        .await;
    assert!(matches!(queued, End::Queued { .. }));
    rig.agent.answer_next([Placement::Lost]);
    rig.end_turn(&s).await;
    let rig = rig.restart().await;
    let waiting = rig.waiting(&s).await;
    let [entry] = waiting.as_slice() else {
        panic!("uncertain queue missing")
    };
    assert_eq!(
        entry.hold_reason,
        Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent)
    );
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
        1
    );
    let delete = Action::DeleteQueued {
        target_request_id: request,
        expected_version: version(entry.version),
    };
    let removed = rig
        .ending(&sender, rig.command(&s, &rig.new_request_id(), delete))
        .await;
    assert!(matches!(
        removed,
        End::QueueChanged {
            change: QueueChange::Deleted,
            ..
        }
    ));
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
        0
    );
    rig.close().await;
}

#[tokio::test]
async fn attachment_frame_overflow_refuses_inline_and_staged_prompts_before_claim() {
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("frame", Some(&w)).await;
    let sender = driver(person(1), &w);
    let mut raw = RAW.to_vec();
    raw.resize(10 * 1024 * 1024, 0);
    let mut ids = Vec::new();
    for _ in 0..5 {
        ids.push(upload_bytes(&rig, &session, &sender, &raw).await);
    }
    for queue in [false, true] {
        if queue {
            rig.agent.begin_turn(turn("busy"));
        }
        let parts = ids
            .iter()
            .map(|id| PromptPart::Attachment {
                attachment_id: id.clone(),
            })
            .collect();
        let settings = PromptSettings::unchanged();
        let ask = if queue {
            Action::QueuePrompt { parts, settings }
        } else {
            Action::AutoPrompt { parts, settings }
        };
        let id = rig.new_request_id();
        let ending = rig.ending(&sender, rig.command(&session, &id, ask)).await;
        assert!(
            matches!(
                ending,
                End::Refused {
                    reason: Code::PromptTooLarge,
                    ..
                }
            ),
            "{ending:?}"
        );
        assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    }
    let mut begin = begin_image(&rig, &session);
    begin.is_text = true;
    begin.verb = StagedVerb::Queue;
    begin.media_type = "text/plain".into();
    begin.name = "paste".into();
    begin.attachments = ids;
    let text = "keep my text";
    begin.encoded_len = u64::try_from(text.len())
        .expect("text length")
        .try_into()
        .expect("nonempty");
    begin.sha256_hex = sha256_hex(text.as_bytes());
    let result = transfer_stage(&rig, &session, &sender, begin, text).await;
    assert!(
        matches!(
            result,
            CommandResponse::Answered {
                ending: End::Refused {
                    reason: Code::PromptTooLarge,
                    ..
                },
                ..
            }
        ),
        "{result:?}"
    );
    assert!(rig.waiting(&session).await.is_empty());
    assert_eq!(rig.event_rows().await, 0);
    assert_eq!(
        count_rows(
            &rig.path,
            "SELECT COUNT(*) FROM session_attachments WHERE claimed_by_request_id IS NULL"
        )
        .await,
        5
    );
    rig.clock
        .advance(std::time::Duration::from_secs(600))
        .expect("advance");
    let rig = rig.restart().await;
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
        0
    );
    rig.close().await;
}

#[tokio::test]
async fn attachment_one_byte_over_the_limit_has_the_same_padded_length_but_cannot_finalize() {
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("one-over", Some(&w)).await;
    let sender = driver(person(1), &w);
    let mut raw = RAW.to_vec();
    raw.resize(10 * 1024 * 1024 + 1, 0);
    let encoded = STANDARD.encode(raw);
    let mut begin = begin_image(&rig, &session);
    begin.encoded_len = u64::try_from(encoded.len())
        .expect("encoded length")
        .try_into()
        .expect("nonempty");
    begin.sha256_hex = sha256_hex(encoded.as_bytes());
    let result = transfer_stage(&rig, &session, &sender, begin, &encoded).await;
    assert!(
        matches!(
            result,
            CommandResponse::Answered {
                ending: End::Refused {
                    reason: Code::PromptTooLarge,
                    ..
                },
                ..
            }
        ),
        "{result:?}"
    );
    assert_eq!(
        count_rows(&rig.path, "SELECT COUNT(*) FROM session_attachments").await,
        0
    );
    rig.close().await;
}

#[tokio::test]
async fn queued_pdf_stays_visible_when_the_agent_now_accepts_only_images() {
    use switchboard_session_payloads::{WaitingReason, session_client::AttachmentLimits};
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("pdf", Some(&w)).await;
    let sender = driver(person(1), &w);
    let id = upload_bytes(&rig, &session, &sender, b"%PDF-test").await;
    rig.agent.begin_turn(turn("running"));
    let request = rig.new_request_id();
    let ask = rig.command(&session, &request, action(&id, true));
    assert!(matches!(rig.ending(&sender, ask).await, End::Queued { .. }));
    rig.agent.set_attachment_limits(Some(AttachmentLimits {
        media_types: vec!["image/png".into()],
        max_bytes: 10 * 1024 * 1024,
        measured: true,
        max_count: 32,
    }));
    rig.end_turn(&session).await;
    let waiting = rig.waiting(&session).await;
    let [entry] = waiting.as_slice() else {
        panic!("waiting PDF disappeared")
    };
    assert_eq!(entry.request_id, request);
    assert_eq!(entry.hold_reason, Some(WaitingReason::ContentUnsupported));
    assert!(entry.cannot_be_sent());
    assert_eq!(rig.agent.prompt_calls_for(&request), 0);
    assert_eq!(
        count_rows(
            &rig.path,
            "SELECT COUNT(*) FROM session_attachments WHERE claimed_by_request_id IS NOT NULL"
        )
        .await,
        1
    );
    rig.close().await;
}
