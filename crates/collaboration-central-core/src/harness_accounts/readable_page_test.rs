use super::*;
use std::cell::Cell;

#[tokio::test]
async fn damaged_account_rows_refill_a_full_page_until_the_readable_lookahead() {
    for first_good in [false, true] {
        let calls = Cell::new(0);
        let mut input = Vec::new();
        if first_good {
            input.push("first".to_owned());
        }
        input.extend((0..20).map(|i| format!("damaged-{i}")));
        input.extend(["good".to_owned(), "surplus".to_owned()]);
        let (page, skipped) = readable_page(
            1u16.try_into().unwrap(),
            "id",
            text(""),
            text(""),
            |cursor, _, count| {
                assert_eq!(count, number(2).unwrap());
                calls.set(calls.get() + 1);
                let start = input
                    .iter()
                    .position(|id| text(id.as_str()) == cursor)
                    .map_or(0, |i| i + 1);
                let rows = input
                    .iter()
                    .skip(start)
                    .take(2)
                    .map(|id| vec![text(id.as_str()), text(id.as_str()), text("codex")])
                    .collect();
                std::future::ready(Ok(ReadOutcome {
                    columns: vec!["id".into(), "machine_id".into(), "harness".into()],
                    rows,
                }))
            },
            |rows, row| {
                let id = string(rows, row, "id")?;
                if id.starts_with("damaged") {
                    return Err(corrupt("value"));
                }
                Ok(id.to_owned())
            },
        )
        .await
        .unwrap();
        assert_eq!(
            page,
            if first_good {
                ["first", "good"]
            } else {
                ["good", "surplus"]
            }
        );
        assert_eq!(skipped.count(), 20);
        assert_eq!(calls.get(), 11);
    }
}
