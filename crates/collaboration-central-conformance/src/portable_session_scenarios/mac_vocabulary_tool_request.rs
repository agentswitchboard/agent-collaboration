//! Supplement Proof 3: two-Mac both-hosts scenario.
//!
//! Child Mac (vocabulary 2) raises a `ToolRequest`. Parent Mac (no
//! vocabulary header -> v0, validated strictly against `mac-vocabulary-0.json`
//! by `OldMacReader`) reads the notice sentence without Allow options, tries
//! to decide with the hidden Allow option and receives `Invalid`, passes the
//! request on to People, the Person reads the full `ToolRequest` and
//! allows it, Child Mac receives `DeliverEnding` with Allow, and Parent Mac
//! reads again and gets `Standing { Decided { by: Person } }`.

use approval_request_protocol::{
    Answer, ApprovalDecideReply, ApprovalDestination, ApprovalNoticeReply, ApprovalReadReply,
    ApprovalSessionCall, Attachment, AttachmentKind, DecideApprovalAsSessionReply,
    DecideApprovalAsSessionRequest, DecidedBy, Ending, InvalidAnswer, Label, Location,
    OLDER_MAC_MAX_OPTION_ORDINAL, OLDER_MAC_NOTICE, OfferedOption, OfferedOptionId, OfferedOptions,
    OptionEffect, OptionLifetime, PassOnApprovalReply, PassOnApprovalRequest, ProposedChange,
    ProviderAnswer, ProviderHolder, Raise, ReadApprovalForSessionReply,
    ReadApprovalForSessionRequest, RegisterRunReply, RouterRunId, ToolInput, ToolKind,
    ToolRequestOffer, ToolRequestOfferFields,
};
use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkFrame, MacCall, MacCallKind, MacLinkRpc, TypedCallResult,
    approval_rpc::{
        ApprovalHolderTarget, ApprovalNoticeRpc, ApprovalServiceTarget, DecideApprovalAsSessionRpc,
        PassOnApprovalForSessionRpc, ReadApprovalForSessionRpc,
    },
    person_link_rpc::{
        DecidePersonApproval, DecidePersonApprovalRpc, ReadPersonApproval, ReadPersonApprovalRpc,
    },
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use fleet_identity_protocol::{
    AttachmentGeneration, HarnessKind, PresentedSessionSecret, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, SessionCreator, SessionKind,
};
use fleet_rpc::Envelope;
use serde_json::json;

use super::{
    super::{
        BoundSession, MACHINE_B, PortableSessionFixture, call_central, connect_ready_machine,
        install_owner_and_member_floors, owner_with_fresh_2fa, reattach_and_bind, uuid_key,
    },
    OldMacReader,
};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{next_ending, raise, register_run, require_receipt},
};

pub async fn run_two_mac_tool_request_scenario(
    fixture: &impl PortableSessionFixture,
) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    let child_mac = fixture.machine_a()?;
    let parent_mac = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf601), true)
        .await?;
    install_owner_and_member_floors(fixture, 1, 1).await?;

    // Child Mac connects with MacVocabulary::CURRENT (2).
    let mut child_sock =
        connect_ready_machine(fixture, &child_mac, &[MacCallKind::DeliverEnding]).await?;
    // Parent Mac connects with NO vocabulary header (v0) and validates every frame against
    // stored `mac-vocabulary-0.json`.
    let mut parent_reader = OldMacReader::new(
        fixture
            .connect_machine_with_headers(&parent_mac.bearer, &[])
            .await?,
    )?;
    parent_reader
        .send(LinkFrame::Data(DataFrame::MacCapabilities(
            central_link_protocol::MacCapabilities {
                handled_calls: central_link_protocol::HandledMacCalls::try_from(vec![
                    MacCallKind::ApprovalNotice,
                ])?,
            },
        )))
        .await?;

    let router_run: RouterRunId = uuid_key(0xf602).parse()?;
    assert_eq!(
        register_run(&mut child_sock, &org, &router_run).await?,
        RegisterRunReply::Registered {}
    );
    let holder_target = ApprovalHolderTarget {
        organization_id: org.clone(),
        machine_id: child_mac.machine_id.clone(),
        enrollment_id: child_mac.enrollment_id.clone(),
        router_run: router_run.clone(),
    };

    let parent = parent_reader
        .register_ordinary(&org, &ws, &parent_mac, "old-mac-parent", 0xf610)
        .await?;
    let delegate_raw = parent_reader
        .call_central::<RegisterFleetSessionRpc>(
            org.clone(),
            RegisterFleetSession {
                agent_session_id: "new-mac-child-initial".parse()?,
                workspace_id: Some(ws.clone()),
                agent_program: HarnessKind::Codex,
                session_kind: SessionKind::Delegate {
                    parent: parent.central_session_id.clone(),
                },
                creator: SessionCreator::Session {
                    session_id: parent.central_session_id.clone(),
                    presented: PresentedSessionSecret::Secret {
                        secret: parent.secret.clone(),
                    },
                },
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
            0xf612,
        )
        .await?;
    let TypedCallResult::Answered { reply } = delegate_raw else {
        return Err(format!("expected answered delegate register, got {delegate_raw:?}").into());
    };
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    } = RegisterFleetSessionRpc::take_reply(reply)
        .ok_or("unexpected delegate register reply")?
        .body
    else {
        return Err("expected Registered for delegate".into());
    };
    let child_on_parent = BoundSession {
        central_session_id,
        address,
        enrollment_id: parent_mac.enrollment_id.clone(),
        generation: AttachmentGeneration::INITIAL,
        secret,
    };
    let mut owner_sock = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    let child = reattach_and_bind(
        fixture,
        &mut owner_sock,
        &mut child_sock,
        &child_on_parent,
        &child_mac,
        "new-mac-child",
        0xf614,
    )
    .await?;

    let long_cmd = format!("echo {}", "y".repeat(4_995));
    let request_id: approval_request_protocol::ApprovalRequestId = uuid_key(0xf620).parse()?;
    let offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title: long_cmd.clone(),
        tool: Some("run_command".to_owned()),
        kind: ToolKind::Execute,
        input: ToolInput::Reported {
            json: serde_json::to_string(&json!({
                "CommandLine": long_cmd,
                "IsDaemon": false,
                "scale": 0.5
            }))?,
        },
        changes: vec![ProposedChange {
            path: "/tmp/a.txt".to_owned(),
            old_text: Some("before".to_owned()),
            new_text: "after".to_owned(),
        }],
        texts: vec!["Run shell command".to_owned()],
        locations: vec![Location {
            path: "/tmp/a.txt".to_owned(),
            line: Some(7),
        }],
        attachments: vec![Attachment {
            kind: AttachmentKind::Resource,
            name: Some("spec.md".to_owned()),
            size: Some(128),
        }],
        options: OfferedOptions::new(vec![
            OfferedOption {
                id: OfferedOptionId::new(1)?,
                label: Label::new("Allow once")?,
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            },
            OfferedOption {
                id: OfferedOptionId::new(2)?,
                label: Label::new("Decline")?,
                effect: OptionEffect::Decline,
                lasts: OptionLifetime::ThisRequest {},
            },
        ])?,
    })?;
    let raise_req = Raise::ToolRequest {
        request_id: request_id.clone(),
        holder: ProviderHolder {
            session_id: child.central_session_id.clone(),
            router_run,
        },
        offer: offer.clone(),
    };
    require_receipt(raise(&mut child_sock, &org, raise_req).await?)?;

    // Parent Mac receives ApprovalNotice (valid against mac-vocabulary-0.json) and acknowledges it.
    let LinkFrame::Data(DataFrame::CallMac {
        correlation_id: notice_corr,
        request: notice_req,
    }) = parent_reader.receive().await?
    else {
        return Err("expected ApprovalNotice on old Parent Mac".into());
    };
    let MacCall::ApprovalNotice(notice) = *notice_req else {
        return Err("expected MacCall::ApprovalNotice".into());
    };
    assert_eq!(notice.body.request_id, request_id);
    parent_reader
        .send(LinkFrame::Data(DataFrame::MacCallReply {
            correlation_id: notice_corr,
            result: Box::new(TypedCallResult::Answered {
                reply: ApprovalNoticeRpc::reply(Envelope {
                    target: notice.target,
                    body: ApprovalNoticeReply::Received {},
                }),
            }),
        }))
        .await?;

    let service_target = ApprovalServiceTarget {
        organization_id: org.clone(),
    };

    // 1. Old Parent Mac reads the request: gets downgraded ProviderApproval with notice sentence
    //    and ONLY Decline (id 2), passing mac-vocabulary-0.json!
    let read_raw = parent_reader
        .call_central::<ReadApprovalForSessionRpc>(
            service_target.clone(),
            ApprovalSessionCall {
                session_id: parent.central_session_id.clone(),
                secret: parent.secret.clone(),
                input: ReadApprovalForSessionRequest {
                    request_id: request_id.clone(),
                },
            },
            0xf630,
        )
        .await?;
    let TypedCallResult::Answered { reply } = read_raw else {
        return Err(format!("expected answered ReadApprovalForSession, got {read_raw:?}").into());
    };
    let ReadApprovalForSessionReply::Request { view } =
        ReadApprovalForSessionRpc::take_reply(reply)
            .ok_or("unexpected reply variant")?
            .body
    else {
        return Err("expected Request view on old Parent Mac".into());
    };
    let Some(shown_offer) = view.provider_approval_offer() else {
        return Err(format!("expected downgraded ProviderApproval, got {view:?}").into());
    };
    assert_eq!(shown_offer.title().as_str(), "run_command");
    assert_eq!(
        shown_offer.description().map(|d| d.as_str()),
        Some(OLDER_MAC_NOTICE)
    );
    assert_eq!(shown_offer.options().as_slice().len(), 1);
    let Some(only_option) = shown_offer.options().as_slice().first() else {
        return Err("expected one decline option on old Parent Mac".into());
    };
    assert_eq!(only_option.id.get(), 2);

    // 2. Old Parent Mac tries to decide with the unseen Allow option (1): refused with Invalid!
    let decide_raw = parent_reader
        .call_central::<DecideApprovalAsSessionRpc>(
            service_target.clone(),
            ApprovalSessionCall {
                session_id: parent.central_session_id.clone(),
                secret: parent.secret.clone(),
                input: DecideApprovalAsSessionRequest {
                    request_id: request_id.clone(),
                    operation_id: uuid_key(0xf631).parse()?,
                    value: Answer::Approval {
                        option_id: OfferedOptionId::new(1)?,
                    },
                },
            },
            0xf632,
        )
        .await?;
    let TypedCallResult::Answered { reply } = decide_raw else {
        return Err(
            format!("expected answered DecideApprovalAsSession, got {decide_raw:?}").into(),
        );
    };
    assert!(matches!(
        DecideApprovalAsSessionRpc::take_reply(reply)
            .ok_or("unexpected decide reply")?
            .body,
        DecideApprovalAsSessionReply::Invalid {
            reason: InvalidAnswer::UnofferedOption { option_id }
        } if option_id.get() <= OLDER_MAC_MAX_OPTION_ORDINAL
    ));

    // 3. Old Parent Mac passes the request on to People.
    let pass_raw = parent_reader
        .call_central::<PassOnApprovalForSessionRpc>(
            service_target.clone(),
            ApprovalSessionCall {
                session_id: parent.central_session_id.clone(),
                secret: parent.secret.clone(),
                input: PassOnApprovalRequest {
                    request_id: request_id.clone(),
                    operation_id: uuid_key(0xf633).parse()?,
                },
            },
            0xf634,
        )
        .await?;
    let TypedCallResult::Answered { reply } = pass_raw else {
        return Err(format!("expected answered PassOn, got {pass_raw:?}").into());
    };
    assert_eq!(
        PassOnApprovalForSessionRpc::take_reply(reply)
            .ok_or("unexpected pass-on reply")?
            .body,
        PassOnApprovalReply::PassedOn {
            to: ApprovalDestination::People {}
        }
    );

    // 4. Person reads the FULL ToolRequest and allows option 1.
    let person_read_raw = call_central::<ReadPersonApprovalRpc>(
        &mut owner_sock,
        org.clone(),
        ReadPersonApproval {
            request_id: request_id.clone(),
        },
        0xf640,
    )
    .await?;
    let TypedCallResult::Answered { reply } = person_read_raw else {
        return Err(
            format!("expected answered ReadPersonApproval, got {person_read_raw:?}").into(),
        );
    };
    let ApprovalReadReply::Request { view: person_view } =
        *ReadPersonApprovalRpc::take_reply(reply)
            .ok_or("unexpected person read reply")?
            .body
    else {
        return Err("expected Request view for Person".into());
    };
    assert_eq!(person_view.provider_tool_request_offer(), Some(&offer));

    let person_decide_raw = call_central::<DecidePersonApprovalRpc>(
        &mut owner_sock,
        org.clone(),
        DecidePersonApproval {
            request_id: request_id.clone(),
            operation_id: uuid_key(0xf641).parse()?,
            answer: Answer::Approval {
                option_id: OfferedOptionId::new(1)?,
            },
        },
        0xf642,
    )
    .await?;
    let TypedCallResult::Answered { reply } = person_decide_raw else {
        return Err(
            format!("expected answered DecidePersonApproval, got {person_decide_raw:?}").into(),
        );
    };
    assert!(matches!(
        DecidePersonApprovalRpc::take_reply(reply)
            .ok_or("unexpected person decide reply")?
            .body,
        ApprovalDecideReply::SavedDecision { .. }
    ));

    // 5. Child Mac receives DeliverEnding with Allow (option 1) by Person.
    let (_, delivered) = next_ending(&mut child_sock, &holder_target).await?;
    assert_eq!(delivered.request_id(), &request_id);
    assert!(matches!(
        delivered.into_ending(),
        Ending::Decided {
            answer: ProviderAnswer::Approval { option_id },
            by: DecidedBy::Person { .. }
        } if option_id.get() == 1
    ));

    // 6. Old Parent Mac reads again and gets Standing { Decided { by: Person } }, still valid
    //    under mac-vocabulary-0.json and never dropping the socket!
    let read_after_raw = parent_reader
        .call_central::<ReadApprovalForSessionRpc>(
            service_target,
            ApprovalSessionCall {
                session_id: parent.central_session_id.clone(),
                secret: parent.secret.clone(),
                input: ReadApprovalForSessionRequest { request_id },
            },
            0xf650,
        )
        .await?;
    let TypedCallResult::Answered { reply } = read_after_raw else {
        return Err(format!("expected answered second read, got {read_after_raw:?}").into());
    };
    let ReadApprovalForSessionReply::Request { view: after_view } =
        ReadApprovalForSessionRpc::take_reply(reply)
            .ok_or("unexpected second read reply")?
            .body
    else {
        return Err("expected Request view after person decision".into());
    };
    let after_json = serde_json::to_value(&after_view)?;
    assert_eq!(
        after_json.pointer("/kind"),
        Some(&json!("providerApproval"))
    );
    assert_eq!(after_json.pointer("/state/kind"), Some(&json!("ended")));
    assert_eq!(
        after_json.pointer("/state/ending/kind"),
        Some(&json!("standing"))
    );
    assert_eq!(
        after_json.pointer("/state/ending/ending/kind"),
        Some(&json!("decided"))
    );
    assert_eq!(
        after_json.pointer("/state/ending/ending/by/kind"),
        Some(&json!("person"))
    );
    assert!(!parent_reader.is_dropped());
    Ok(())
}
