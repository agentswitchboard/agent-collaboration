//! The secret checks of this package are only as good as what the captured log keeps.

use super::captured_log::CapturedLog;

const NAME: &str = "a token recorded later";
const TOKEN: &str = "synthetic-token-recorded-after-the-span-began";

#[test]
fn a_secret_recorded_on_a_span_after_it_began_is_found_and_not_printed() {
    let log = CapturedLog::install_for_process();
    let span = tracing::debug_span!("request", token = tracing::field::Empty);
    log.assert_free_of(&[(NAME, TOKEN)]);

    span.record("token", TOKEN);

    let failure = std::panic::catch_unwind(|| log.assert_free_of(&[(NAME, TOKEN)]))
        .expect_err("the recorded token is found");
    let message = failure
        .downcast_ref::<String>()
        .expect("a formatted message");
    assert!(message.contains(NAME), "the failure does not name it");
    assert!(!message.contains(TOKEN), "the failure prints the token");
}
