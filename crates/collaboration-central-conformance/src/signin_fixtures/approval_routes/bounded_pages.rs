//! Shared socket checks for count limits, expiry gaps and byte-limited pages.
use super::{
    AnswerClass, ConformanceResult, FixtureWorkspace, InitialApproval, ORGANIZATION, Person,
    PersonApprovalHarness, SEEDED_SESSION, Value, expect, id, json, list, seed, time,
};
use crate::signin_fixtures::approval_rows::seed_raise;
use central_link_protocol::person_link_rpc::APPROVAL_PAGE_BODY_BUDGET_BYTES;

pub(super) fn waiting(request: &str, class: AnswerClass) -> ConformanceResult<Value> {
    let raise = serde_json::to_value(class.raise(request)?)?;
    Ok(
        json!({"requestId": request, "sessionId": SEEDED_SESSION, "kind": raise.get("kind").ok_or("missing kind")?,
        "state":{"kind":"waiting","status":"pending"}, "offer":raise.get("offer").ok_or("missing offer")?,
        "window":{"raisedAt": time(-10)?, "deadline":time(3590)?}}),
    )
}

pub(super) async fn limits(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> ConformanceResult<()> {
    for serial in 1..=101 {
        seed(host, serial, AnswerClass::Once, InitialApproval::Waiting).await?;
    }
    let mut socket = host.person_socket().connect(owner).await?;
    for (call, count) in [
        (list("waiting", None), 50),
        (list("waiting", None).limit(1), 1),
        (list("waiting", None).limit(100), 100),
    ] {
        let items = (102 - count..=101)
            .rev()
            .map(|serial| waiting(&id(serial), AnswerClass::Once))
            .collect::<ConformanceResult<Vec<_>>>()?;
        expect(
            call.call(&mut socket).await?,
            json!({"kind":"page","items":items,"next":id(102-count)}),
        )?;
    }
    seed(host, 102, AnswerClass::Once, InitialApproval::PastDeadline).await?;
    expect(
        list("waiting", None).limit(1).call(&mut socket).await?,
        json!({"kind":"page","items":[],"next":id(102)}),
    )?;
    expect(
        list("waiting", Some(&id(102)))
            .limit(1)
            .call(&mut socket)
            .await?,
        json!({"kind":"page","items":[waiting(&id(101),AnswerClass::Once)?],"next":id(101)}),
    )
}

pub(super) async fn byte_budget(
    host: &impl PersonApprovalHarness,
    owner: &Person,
) -> ConformanceResult<()> {
    // Each field description occupies 12,000 escaped bytes. Three views exceed a frame.
    let fields: Vec<_> = (1..=32)
        .map(|number| {
            json!({"kind":"boolean", "fieldId":number,
        "label":"Continue", "description":"\u{1}".repeat(2000), "required":true})
        })
        .collect();
    let mut expected = Vec::new();
    for serial in (1..=5).rev() {
        let mut raise = serde_json::to_value(AnswerClass::Question.raise(&id(serial))?)?;
        *raise.pointer_mut("/offer/fields").ok_or("missing fields")? = json!(fields);
        seed_raise(
            host,
            ORGANIZATION,
            serial,
            serde_json::from_value(raise.clone())?,
            InitialApproval::Waiting,
            FixtureWorkspace::Approver,
        )
        .await?;
        let mut view = waiting(&id(serial), AnswerClass::Question)?;
        *view.get_mut("offer").ok_or("missing view offer")? =
            raise.get_mut("offer").ok_or("missing raise offer")?.take();
        expected.push(view);
    }
    let mut socket = host.person_socket().connect(owner).await?;
    let mut cursor = None;
    let mut seen = Vec::new();
    for count in [2, 2, 1] {
        let bytes = list("all", cursor.as_deref())
            .limit(10)
            .call(&mut socket)
            .await?
            .answer()?;
        assert!(bytes.len() <= APPROVAL_PAGE_BODY_BUDGET_BYTES);
        let page: Value = serde_json::from_slice(&bytes)?;
        let items = page
            .get("items")
            .and_then(Value::as_array)
            .ok_or("missing approval items")?;
        assert_eq!(items.len(), count);
        seen.extend(items.iter().cloned());
        cursor = if seen.len() < expected.len() {
            Some(id(6 - u32::try_from(seen.len())?))
        } else {
            None
        };
        assert_eq!(page.get("next"), Some(&json!(cursor)));
    }
    assert_eq!(seen, expected);
    Ok(())
}
