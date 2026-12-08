use std::time::Duration;

use hegel::generators as gs;
use router_clock::ClockInstant;
use switchboard_session_events::{LivePartKind, LiveTextAddition, OpenPartText};

use super::LiveTextBatcher;

const INTERVAL: Duration = Duration::from_millis(100);

fn addition(revision: u32, from: usize, text: &str) -> LiveTextAddition {
    LiveTextAddition {
        item_id: "reply".parse().expect("item"),
        part_id: "text".parse().expect("part"),
        part_revision: revision,
        from_byte: u32::try_from(from).expect("offset"),
        text: text.to_owned(),
    }
}

fn joined(kind: LivePartKind, revision: u32, text: &str) -> OpenPartText {
    OpenPartText {
        item_id: "reply".parse().expect("item"),
        part_id: "text".parse().expect("part"),
        kind,
        part_revision: revision,
        text: text.to_owned(),
    }
}

/// A reader that joins after any prefix of the pieces, then is offered every piece from the
/// start again (as a stream subscribed before the join would), rebuilds exactly the source
/// text: covered pieces are dropped, nothing is lost or doubled, and sends stay contiguous.
#[hegel::test(test_cases = 300)]
fn a_reader_joining_anywhere_rebuilds_the_source_text_exactly(case: hegel::TestCase) {
    let pieces: Vec<String> = (0..case.draw(gs::integers::<u8>().max_value(12)))
        .map(|index| {
            let width = usize::from(case.draw(gs::integers::<u8>().max_value(5)));
            format!("{index}é{}", "x".repeat(width))
        })
        .collect();
    let source: String = pieces.concat();
    let joined_after = usize::from(case.draw(gs::integers::<u8>().max_value(12))).min(pieces.len());
    let join_text: String = pieces[..joined_after].concat();
    let mut batcher = LiveTextBatcher::after_join(
        &[joined(LivePartKind::Text, 1, &join_text)],
        INTERVAL,
        16 * 1024,
    );
    let mut rebuilt = join_text;
    let mut offset = 0;
    let mut now = ClockInstant::ZERO;
    for piece in &pieces {
        batcher.add(&addition(1, offset, piece), now);
        offset += piece.len();
        if case.draw(gs::booleans()) {
            now = now.after(INTERVAL);
            for sent in batcher.take_batch() {
                assert_eq!(
                    usize::try_from(sent.from_byte).expect("offset"),
                    rebuilt.len(),
                    "each send continues where the reader's text ends"
                );
                rebuilt.push_str(&sent.text);
            }
        }
    }
    for sent in batcher.take_batch() {
        assert_eq!(
            usize::try_from(sent.from_byte).expect("offset"),
            rebuilt.len()
        );
        rebuilt.push_str(&sent.text);
    }
    assert_eq!(rebuilt, source);
}

#[test]
fn many_pieces_a_second_are_sent_about_ten_times_a_second() {
    let mut batcher =
        LiveTextBatcher::after_join(&[joined(LivePartKind::Text, 1, "")], INTERVAL, 16 * 1024);
    let mut now = ClockInstant::ZERO;
    let mut sends = 0;
    // 363 one-byte pieces over one second; each piece's offset is its index.
    for index in 0..363_u64 {
        let at = ClockInstant::ZERO.after(Duration::from_micros(index * 1_000_000 / 363));
        if batcher.next_send().is_some_and(|due| due <= at) {
            now = at;
            sends += batcher.take_batch().len();
        }
        let offset = usize::try_from(index).expect("offset");
        batcher.add(&addition(1, offset, "w"), at.max(now));
    }
    sends += batcher.take_batch().len();
    assert!((9..=11).contains(&sends), "{sends} sends for 363 pieces");
}

#[test]
fn older_revisions_are_dropped_and_tool_output_keeps_its_newest_window() {
    let mut text = LiveTextBatcher::after_join(&[joined(LivePartKind::Text, 2, "ab")], INTERVAL, 4);
    text.add(&addition(1, 2, "old"), ClockInstant::ZERO);
    assert!(
        text.take_batch().is_empty(),
        "an older revision's text is stale"
    );
    text.begin_revision(
        &"reply".parse().expect("item"),
        &"text".parse().expect("part"),
        LivePartKind::Text,
        3,
    );
    text.add(&addition(3, 0, "fresh"), ClockInstant::ZERO);
    assert_eq!(text.take_batch(), vec![addition(3, 0, "fresh")]);

    let mut tool =
        LiveTextBatcher::after_join(&[joined(LivePartKind::ToolOutput, 1, "ab")], INTERVAL, 4);
    tool.add(&addition(1, 2, "cdef"), ClockInstant::ZERO);
    tool.add(&addition(1, 6, "gh"), ClockInstant::ZERO);
    assert_eq!(
        tool.take_batch(),
        vec![addition(1, 4, "efgh")],
        "the newest four bytes are sent, starting where they sit in the whole output"
    );
    tool.add(&addition(1, 8, "i"), ClockInstant::ZERO);
    assert_eq!(tool.take_batch(), vec![addition(1, 8, "i")]);
}

#[test]
fn another_items_save_sends_nothing_early_and_its_own_save_sends_only_its_text() {
    let other = OpenPartText {
        item_id: "other".parse().expect("item"),
        ..joined(LivePartKind::Text, 1, "")
    };
    let mut batcher = LiveTextBatcher::after_join(
        &[joined(LivePartKind::Text, 1, ""), other],
        INTERVAL,
        16 * 1024,
    );
    batcher.add(&addition(1, 0, "reply text"), ClockInstant::ZERO);
    batcher.add(
        &LiveTextAddition {
            item_id: "other".parse().expect("item"),
            ..addition(1, 0, "other text")
        },
        ClockInstant::ZERO,
    );

    let own = batcher.take_item(&"reply".parse().expect("item"));
    assert_eq!(own, vec![addition(1, 0, "reply text")]);
    assert_eq!(
        batcher.next_send(),
        Some(ClockInstant::ZERO.after(INTERVAL)),
        "the other item's text still waits for the deadline"
    );
    assert!(
        batcher
            .take_item(&"absent".parse().expect("item"))
            .is_empty()
    );
    assert_eq!(batcher.take_batch().len(), 1);
    assert_eq!(batcher.next_send(), None);
}
