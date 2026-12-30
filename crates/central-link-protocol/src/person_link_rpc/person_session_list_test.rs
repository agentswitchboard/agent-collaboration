use super::*;
use serde_json::json;
use workspace_ids::{MachineId, SessionId};

fn id(prefix: u16, suffix: u64) -> String {
    format!("019ac19f-aa00-7000-{prefix:04x}-{suffix:012x}")
}

/// Session `n`, newest first by registration, with an agent session id of
/// `id_bytes` bytes and a title of `title` (or none).
fn session(n: u64, id_bytes: usize, title: Option<String>) -> PersonSessionSummary {
    PersonSessionSummary {
        central_session_id: id(0x8000, 0xffff_ffff - n).parse().unwrap(),
        read_address: SessionRef {
            machine_id: id(0x8001, n % 3).parse::<MachineId>().unwrap(),
            session_id: SessionId::try_from("s".repeat(id_bytes.max(1))).unwrap(),
        },
        attachment_generation: AttachmentGeneration::try_from(n + 1).unwrap(),
        workspace_id: id(0x8002, n % 2).parse().unwrap(),
        agent_program: HarnessKind::Codex,
        title: title.map(|title| SessionTitle::try_from(title).unwrap()),
        working_folder: None,
        summary: None,
        closed_at: None,
        session_state: PersonSessionState::Active,
        registered_at: "2030-03-17T17:00:00.000Z".to_owned().try_into().unwrap(),
        settled_at: None,
    }
}

#[test]
fn request_reads_strictly_with_defaults_and_bounds() {
    let empty: ListPersonSessions = serde_json::from_value(json!({})).unwrap();
    assert_eq!(empty.limit.get(), PERSON_SESSION_PAGE_LIMIT);
    assert_eq!(empty.title_contains, None);
    assert_eq!(empty.after, None);
    assert!(!empty.include_extended_metadata);
    let legacy: ListPersonSessions =
        serde_json::from_value(json!({"includeExtendedMetadata": false})).unwrap();
    assert_eq!(legacy, empty);
    assert!(
        serde_json::to_value(legacy)
            .unwrap()
            .get("includeExtendedMetadata")
            .is_none()
    );

    let full = json!({
        "titleContains": "50%_done\\",
        "after": {
            "registeredAt": "2030-03-17T17:00:00.000Z",
            "centralSessionId": id(0x8000, 7),
        },
        "limit": 7,
        "includeExtendedMetadata": true,
    });
    let decoded: ListPersonSessions = serde_json::from_value(full.clone()).unwrap();
    assert_eq!(serde_json::to_value(&decoded).unwrap(), full);

    for rejected in [
        json!({"includeExtendedMetadata": null}),
        json!({"includeExtendedMetadata": "true"}),
        json!({"limit": 0}),
        json!({"limit": 101}),
        json!({"titleContains": ""}),
        json!({"titleContains": "x".repeat(1025)}),
        json!({"after": {"registeredAt": "2030-03-17T17:00:00Z", "centralSessionId": id(0x8000, 7)}}),
        json!({"after": {"registeredAt": "2030-03-17T17:00:00.000Z"}}),
        json!({"workspaceId": id(0x8002, 0)}),
    ] {
        assert!(
            serde_json::from_value::<ListPersonSessions>(rejected.clone()).is_err(),
            "{rejected}"
        );
    }
}

#[test]
fn page_and_summary_round_trip_and_name_every_field() {
    let mut ended = session(1, 4096, Some("\u{1}".repeat(1024)));
    ended.session_state = PersonSessionState::Ended;
    ended.working_folder = Some("/fixture/project".parse().unwrap());
    ended.summary = Some("Release notes".parse().unwrap());
    ended.settled_at = Some("2030-03-17T17:00:01.000Z".to_owned().try_into().unwrap());
    let page = PersonSessionPage {
        unreadable_records: None,
        sessions: vec![ended, session(2, 8, None)],
        next: Some(session(2, 8, None).cursor()),
    };
    let encoded = serde_json::to_value(&page).unwrap();
    assert_eq!(encoded["sessions"][0]["workingFolder"], "/fixture/project");
    assert_eq!(encoded["sessions"][0]["summary"], "Release notes");
    assert_eq!(
        encoded["sessions"][1],
        json!({
            "centralSessionId": id(0x8000, 0xffff_ffff - 2),
            "readAddress": {"machineId": id(0x8001, 2), "sessionId": "ssssssss"},
            "attachmentGeneration": 3,
            "workspaceId": id(0x8002, 0),
            "agentProgram": "codex",
            "title": null,
            "sessionState": "active",
            "registeredAt": "2030-03-17T17:00:00.000Z",
            "settledAt": null,
        })
    );
    assert_eq!(
        serde_json::from_value::<PersonSessionPage>(encoded.clone()).unwrap(),
        page
    );
    for required in ["title", "attachmentGeneration"] {
        let mut missing = encoded.clone();
        missing["sessions"][1]
            .as_object_mut()
            .unwrap()
            .remove(required);
        assert!(
            serde_json::from_value::<PersonSessionPage>(missing).is_err(),
            "{required} is required"
        );
    }
    let mut zero_generation = encoded;
    zero_generation["sessions"][1]["attachmentGeneration"] = json!(0);
    assert!(serde_json::from_value::<PersonSessionPage>(zero_generation).is_err());
}

#[test]
fn a_page_that_fits_whole_sets_next_only_when_the_store_has_more() {
    let all: Vec<_> = (0..3)
        .map(|n| session(n, 8, Some(format!("t{n}"))))
        .collect();
    let last = PersonSessionPage::fill_within(all.clone(), false, usize::MAX).unwrap();
    let more = PersonSessionPage::fill_within(all.clone(), true, usize::MAX).unwrap();
    let empty = PersonSessionPage::fill_within(Vec::new(), false, usize::MAX).unwrap();
    assert_eq!(last.sessions, all);
    assert_eq!(last.next, None);
    assert_eq!(more.next, Some(all[2].cursor()));
    assert_eq!(
        empty,
        PersonSessionPage {
            unreadable_records: None,
            sessions: Vec::new(),
            next: None
        }
    );
}

/// Every page fits its budget exactly as encoded, and the cursor of a page
/// cut short names the last session it carries.
#[test]
fn a_page_cut_by_bytes_fits_its_budget_and_continues_after_its_last_session() {
    let all: Vec<_> = (0..20)
        .map(|n| session(n, 600, Some("b".repeat(400))))
        .collect();
    let one = serde_json::to_vec(&all[0]).unwrap().len();
    let budget = 23 + 5 * (one + 1) + 120;
    let page = PersonSessionPage::fill_within(all.clone(), false, budget).unwrap();
    assert!(serde_json::to_vec(&page).unwrap().len() <= budget);
    assert!(!page.sessions.is_empty() && page.sessions.len() < all.len());
    assert_eq!(
        page.next,
        page.sessions.last().map(PersonSessionSummary::cursor)
    );
}

#[test]
fn a_session_too_large_for_any_page_is_refused_rather_than_skipped() {
    let large = session(1, 64, Some("title".to_owned()));
    let bytes = serde_json::to_vec(&large).unwrap().len();
    assert_eq!(
        PersonSessionPage::fill_within(vec![large.clone(), session(2, 1, None)], false, bytes),
        Err(PersonSessionPageBudgetError::SessionTooLarge {
            central_session_id: large.central_session_id,
            bytes,
        })
    );
}

#[test]
fn unreadable_count_is_absent_on_clean_pages_and_round_trips_on_partial_pages() {
    let mut page = PersonSessionPage {
        sessions: vec![],
        next: None,
        unreadable_records: None,
    };
    assert_eq!(
        serde_json::to_string(&page).unwrap(),
        r#"{"sessions":[],"next":null}"#
    );
    page.unreadable_records = Some(1);
    let value = serde_json::to_value(&page).unwrap();
    assert_eq!(value["unreadableRecords"], 1);
    assert_eq!(
        serde_json::from_value::<PersonSessionPage>(value).unwrap(),
        page
    );
}
