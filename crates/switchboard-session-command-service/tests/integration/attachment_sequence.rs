//! Model the files independently of the queue projection. A history can keep
//! several drafts and one pending prompt, across any number of restarts.
use super::*;
use crate::support::made_up_agent::Placement;
use hegel::generators as gs;
use sqlx::{Connection as _, Row as _};
use std::collections::BTreeMap;
use workspace_ids::RequestId;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Step {
    Upload,
    Multi,
    Prompt,
    Queue,
    SendNow,
    Steer,
    Resume,
    Stop,
    TakeBack,
    Delete,
    CloseReopen,
    Archive,
    Lost,
    FailedSave,
    Restart,
    Time,
    OtherSender,
    OtherSession,
}
use Step::{
    Archive, CloseReopen, Delete, FailedSave, Lost, Multi, OtherSender, OtherSession, Prompt,
    Queue, Restart, Resume, SendNow, Steer, Stop, TakeBack, Time, Upload,
};
type Files = Vec<(AttachmentId, Vec<u8>)>;
struct Pending {
    request: RequestId,
    files: Files,
}
#[derive(Default)]
struct Model {
    drafts: Vec<(u64, Files)>,
    pending: Option<Pending>,
    sent: Vec<(RequestId, Files)>,
}

fn parts(files: &Files) -> Vec<PromptPart> {
    files
        .iter()
        .map(|(id, _)| PromptPart::Attachment {
            attachment_id: id.clone(),
        })
        .collect()
}

impl Model {
    async fn check(&self, rig: &Rig, s: &TestSession, sender: &VerifiedReadPrincipal) {
        let mut expected = BTreeMap::new();
        for (expiry, files) in &self.drafts {
            for (id, raw) in files {
                assert!(
                    expected
                        .insert(id.to_string(), (raw.clone(), None, Some(*expiry)))
                        .is_none()
                );
            }
        }
        let waiting = rig.waiting(s).await;
        if let Some(pending) = &self.pending {
            let [entry] = waiting.as_slice() else {
                panic!("one prompt must wait")
            };
            assert_eq!(entry.request_id, pending.request);
            let ids = entry
                .prompt
                .parts
                .iter()
                .filter_map(|part| match part {
                    switchboard_session_log::AdmittedPart::Attachment { attachment_id, .. } => {
                        Some(attachment_id)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                ids,
                pending.files.iter().map(|(id, _)| id).collect::<Vec<_>>()
            );
            for (id, raw) in &pending.files {
                assert!(
                    expected
                        .insert(
                            id.to_string(),
                            (raw.clone(), Some(pending.request.to_string()), None)
                        )
                        .is_none()
                );
            }
        } else {
            assert!(waiting.is_empty());
        }
        let mut db = sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
            .await
            .expect("model reader");
        let rows=sqlx::query("SELECT attachment_id,session_key,sender_person_id,body,claimed_by_request_id,expires_at_ms FROM session_attachments JOIN session_headers USING(session_log_id)").fetch_all(&mut db).await.expect("files");
        db.close().await.expect("close");
        for row in rows {
            assert_eq!(row.get::<String, _>("session_key"), s.key.as_str());
            assert_eq!(
                row.get::<String, _>("sender_person_id"),
                sender.person_id().as_str()
            );
            let (raw, claim, expiry) = expected
                .remove(&row.get::<String, _>("attachment_id"))
                .expect("unexpected retained bytes");
            assert_eq!(row.get::<Vec<u8>, _>("body"), raw);
            assert_eq!(row.get::<Option<String>, _>("claimed_by_request_id"), claim);
            assert_eq!(
                row.get::<Option<i64>, _>("expires_at_ms"),
                expiry.map(|ms| i64::try_from(ms).expect("expiry"))
            );
        }
        assert!(expected.is_empty(), "missing files {expected:?}");
        let calls = rig.agent.calls();
        assert_eq!(
            calls
                .iter()
                .filter_map(|call| call.prompt_request())
                .count(),
            self.sent.len()
        );
        for (request, files) in &self.sent {
            assert_eq!(rig.agent.prompt_calls_for(request), 1);
            let prompt = rig.agent.prompt_for(request).expect("delivered");
            assert_eq!(prompt.attachments.len(), files.len());
            for (received, (id, raw)) in prompt.attachments.iter().zip(files) {
                assert_eq!(&received.id, id);
                assert_eq!(&STANDARD.decode(&received.encoded).expect("base64"), raw);
            }
        }
    }

    fn choices(&self, now: u64) -> Vec<Step> {
        let mut choices = vec![Upload, Multi, Time, Restart];
        if self.pending.is_some() {
            choices.extend([
                SendNow,
                Resume,
                Stop,
                TakeBack,
                Delete,
                CloseReopen,
                Archive,
            ]);
        }
        if self.drafts.iter().any(|(expiry, _)| *expiry > now) {
            choices.extend([OtherSender, OtherSession]);
            if self.pending.is_none() {
                choices.extend([Prompt, Queue, Queue, Queue, Steer, Lost, FailedSave]);
            }
        }
        choices
    }
}

async fn sequence(case: hegel::TestCase, counts: &mut BTreeMap<Step, u32>) {
    let mut rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("first", Some(&w)).await;
    let other = rig.add_session("other", Some(&w)).await;
    let sender = driver(person(1), &w);
    let mut model = Model::default();
    for n in 0..24u8 {
        let step = case.draw(gs::sampled_from(model.choices(rig.now_ms())));
        let now = rig.now_ms();
        match step {
            Upload | Multi => {
                let count = if step == Multi {
                    case.draw(gs::integers::<u8>().min_value(2).max_value(4))
                } else {
                    1
                };
                let mut files = vec![];
                for index in 0..count {
                    let mut raw = RAW.to_vec();
                    raw.extend([n, index, case.draw(gs::integers::<u8>())]);
                    files.push((upload_bytes(&rig, &session, &sender, &raw).await, raw));
                }
                model.drafts.retain(|(expiry, _)| *expiry > now);
                model.drafts.push((now + 600_000, files));
            }
            Time => rig
                .clock
                .advance(std::time::Duration::from_secs(
                    case.draw(gs::sampled_from(vec![1, 599, 600, 601])),
                ))
                .expect("advance"),
            Restart => {
                rig = rig.restart().await;
                model.drafts.retain(|(expiry, _)| *expiry > now);
            }
            Prompt | Queue | Steer | Lost | FailedSave | OtherSender | OtherSession => {
                let available = model
                    .drafts
                    .iter()
                    .enumerate()
                    .filter_map(|(index, (expiry, _))| (*expiry > now).then_some(index))
                    .collect::<Vec<_>>();
                let index = case.draw(gs::sampled_from(available));
                let files = &model.drafts.get(index).expect("draft").1;
                let id = rig.new_request_id();
                let settings = PromptSettings::unchanged();
                let action = match step {
                    Queue | Steer => {
                        let running = turn("active");
                        rig.agent.begin_turn(running.clone());
                        if step == Queue {
                            Action::QueuePrompt {
                                parts: parts(files),
                                settings,
                            }
                        } else {
                            Action::ExplicitSteer {
                                parts: parts(files),
                                target_turn_id: running,
                            }
                        }
                    }
                    _ => Action::AutoPrompt {
                        parts: parts(files),
                        settings,
                    },
                };
                let request = rig.command(
                    if step == OtherSession {
                        &other
                    } else {
                        &session
                    },
                    &id,
                    action,
                );
                if step == Lost {
                    rig.agent.answer_next([Placement::Lost]);
                }
                let lock = if step == FailedSave {
                    Some(lock_the_file(&rig).await)
                } else {
                    None
                };
                let wrong = driver(person(2), &w);
                let outcome = rig
                    .ending(if step == OtherSender { &wrong } else { &sender }, request)
                    .await;
                if let Some(lock) = lock {
                    unlock_the_file(lock).await;
                    assert!(
                        matches!(
                            outcome,
                            End::Refused {
                                reason: Code::RecordingBehind,
                                ..
                            }
                        ),
                        "{outcome:?}"
                    );
                    model.check(&rig, &session, &sender).await;
                    rig = rig.restart().await;
                    model.drafts.retain(|(expiry, _)| *expiry > now);
                } else if matches!(step, OtherSender | OtherSession) {
                    assert!(
                        matches!(
                            outcome,
                            End::Refused {
                                reason: Code::ContentUnsupported,
                                ..
                            }
                        ),
                        "{outcome:?}"
                    );
                } else {
                    let (_, files) = model.drafts.remove(index);
                    if step == Queue {
                        assert!(matches!(outcome, End::Queued { .. }), "{outcome:?}");
                        model.pending = Some(Pending { request: id, files });
                    } else {
                        assert!(
                            matches!(
                                (step, &outcome),
                                (Prompt, End::Started { .. })
                                    | (Steer, End::Steered { .. })
                                    | (Lost, End::MayHaveHappened { .. })
                            ),
                            "{step:?} {outcome:?}"
                        );
                        model.sent.push((id, files));
                        rig.agent.end_turn().expect("turn");
                    }
                }
            }
            Stop => {
                let running = turn("interrupt");
                rig.agent.begin_turn(running.clone());
                let stop = rig
                    .ending(
                        &sender,
                        rig.command(&session, &rig.new_request_id(), interrupt(&running)),
                    )
                    .await;
                assert!(matches!(stop, End::StopRequested { .. }), "{stop:?}");
                rig.end_turn(&session).await;
            }
            CloseReopen => {
                let closed = rig
                    .ending(
                        &sender,
                        rig.command(&session, &rig.new_request_id(), Action::CloseSession),
                    )
                    .await;
                assert!(matches!(closed, End::Closed { .. }), "{closed:?}");
                model.check(&rig, &session, &sender).await;
                let reopened = rig
                    .ending(
                        &sender,
                        rig.command(&session, &rig.new_request_id(), Action::ReopenSession),
                    )
                    .await;
                assert!(matches!(reopened, End::Reopened { .. }), "{reopened:?}");
            }
            SendNow | Resume | TakeBack | Delete | Archive => {
                let pending = model.pending.take().expect("queued");
                let target_request_id = pending.request.clone();
                let expected_version =
                    version(rig.waiting(&session).await.first().expect("entry").version);
                let change = match step {
                    Resume => Action::ResumeQueue,
                    SendNow => Action::SendQueuedNow {
                        target_request_id,
                        expected_version,
                    },
                    TakeBack => Action::PullBackQueued {
                        target_request_id,
                        expected_version,
                    },
                    Delete => Action::DeleteQueued {
                        target_request_id,
                        expected_version,
                    },
                    Archive => Action::ArchiveSession,
                    _ => panic!("expected a waiting prompt operation, got {step:?}"),
                };
                let _ = rig.agent.end_turn();
                let answer = rig
                    .ending(
                        &sender,
                        rig.command(&session, &rig.new_request_id(), change),
                    )
                    .await;
                if step == Archive {
                    assert!(matches!(answer, End::Archived { .. }), "{answer:?}");
                } else {
                    assert!(matches!(answer, End::QueueChanged { .. }), "{answer:?}");
                    if step == TakeBack {
                        let End::QueueChanged {
                            change: QueueChange::PulledBack { parts: returned },
                            ..
                        } = answer
                        else {
                            panic!("pullback")
                        };
                        assert_eq!(returned.len(), pending.files.len());
                        for (part, (id, _)) in returned.iter().zip(&pending.files) {
                            assert!(
                                matches!(part,PulledBackPart::Attachment{attachment_id,..} if attachment_id==id)
                            );
                        }
                        model.drafts.push((now + 600_000, pending.files.clone()));
                        model.check(&rig, &session, &sender).await;
                        model.drafts.pop();
                        let id = rig.new_request_id();
                        let send = Action::AutoPrompt {
                            parts: parts(&pending.files),
                            settings: PromptSettings::unchanged(),
                        };
                        let sent = rig.ending(&sender, rig.command(&session, &id, send)).await;
                        assert!(matches!(sent, End::Started { .. }), "{sent:?}");
                        model.sent.push((id, pending.files));
                    } else if step != Delete {
                        model.sent.push((pending.request, pending.files));
                    }
                    let _ = rig.agent.end_turn();
                }
            }
        }
        model.check(&rig, &session, &sender).await;
        *counts.entry(step).or_default() += 1;
        if step == Archive {
            break;
        }
    }
    rig.close().await;
}

#[test]
fn generated_attachment_histories() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut counts = BTreeMap::new();
    hegel::Hegel::new(|case| runtime.block_on(Box::pin(sequence(case, &mut counts))))
        .settings(hegel::Settings::new().test_cases(64).seed(Some(1384)))
        .run();
    eprintln!("attachment sequence counts {counts:?}");
    for step in [
        Upload,
        Multi,
        Prompt,
        Queue,
        SendNow,
        Steer,
        Resume,
        Stop,
        TakeBack,
        Delete,
        CloseReopen,
        Archive,
        Lost,
        FailedSave,
        Restart,
        Time,
        OtherSender,
        OtherSession,
    ] {
        assert!(
            counts.get(&step).is_some_and(|n| *n >= 2),
            "{step:?}: {counts:?}"
        );
    }
}
