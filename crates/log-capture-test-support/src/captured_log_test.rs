use super::CapturedLog;

#[test]
fn steps_and_secrets_are_read_from_every_level_thread_and_span() {
    let log = CapturedLog::install_for_process();
    tracing::info!("an event without a step");
    std::thread::spawn(|| {
        tracing::trace!(
            step = "save",
            kind = "busy",
            status = 503_u16,
            absent = None::<u16>,
            "text"
        );
    })
    .join()
    .unwrap();
    assert_eq!(log.steps(), ["save kind=busy status=503"]);
    log.assert_free_of(&[("a token", "secret-in-a-span")]);

    let _span = tracing::debug_span!("request", token = "secret-in-a-span").entered();
    let leak = std::panic::catch_unwind(|| {
        log.assert_free_of(&[("a token", "secret-in-a-span")]);
    });
    assert!(leak.is_err());
}
