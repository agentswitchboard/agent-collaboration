use super::with_projected_name;

#[test]
fn only_the_header_name_is_replaced_even_with_quoted_or_multiline_values() {
    let input =
        "---\r\n'name': >-\r\n  old\r\nmetadata:\r\n  name: nested\r\n---\r\nname: body\r\n";
    let expected = "---\r\nname: projected\r\nmetadata:\r\n  name: nested\r\n---\r\nname: body\r\n";
    assert_eq!(with_projected_name(input, "projected"), expected);
    assert_eq!(with_projected_name(expected, "projected"), expected);
}

#[test]
fn missing_name_or_header_keeps_the_description_and_entire_body() {
    assert_eq!(
        with_projected_name("---\ndescription: demo\n---\n# Run", "demo"),
        "---\nname: demo\ndescription: demo\n---\n# Run"
    );
    for body in ["# Run", "---\n# Heading\nname: body", ""] {
        assert_eq!(
            with_projected_name(body, "demo"),
            format!("---\nname: demo\n---\n{body}")
        );
    }
}
