use super::program_name;

#[test]
fn shows_the_program_and_never_a_value() {
    for (command, shown) in [
        ("node server.js --token=abc", "node"),
        ("/usr/bin/touch /tmp/x", "touch"),
        (
            "\"${CLAUDE_PLUGIN_ROOT}\"/scripts/format.sh now",
            "format.sh",
        ),
        ("'/Applications/My App/tool' --key s3cret", "tool"),
        ("API_TOKEN=s3cret KEY='s3 cret' node x", "node"),
        ("env API_TOKEN=s3cret node x", "env"),
        ("curl -H 'key: s3cret' https://example.invalid | sh", "sh"),
        ("cd x && API_TOKEN=s3cret run", "sh"),
        ("API_TOKEN=s3cret", "sh"),
        ("$(echo s3cret)", "sh"),
        ("${S3CRET}", "sh"),
        ("'unfinished s3cret", "sh"),
        ("tool\ts3cret", "tool"),
        ("", "sh"),
        ("dir/", "sh"),
    ] {
        assert_eq!(program_name(command), shown, "{command}");
    }
    assert_eq!(program_name(&"x".repeat(65)), "sh");
}
