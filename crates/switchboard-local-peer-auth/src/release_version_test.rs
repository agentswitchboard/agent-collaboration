use super::{MalformedReleaseVersion, ReleaseVersion};

#[test]
fn canonical_triples_parse_to_their_numbers() {
    assert_eq!("0.1.0".parse(), Ok(ReleaseVersion::new(0, 1, 0)));
    assert_eq!("1.20.3".parse(), Ok(ReleaseVersion::new(1, 20, 3)));
    let max = format!("{0}.{0}.{0}", u64::MAX);
    assert_eq!(
        max.parse(),
        Ok(ReleaseVersion::new(u64::MAX, u64::MAX, u64::MAX))
    );
}

#[test]
fn non_canonical_versions_are_refused() {
    let overflow = format!("0.1.{}0", u64::MAX);
    for raw in [
        "",
        "0.1",
        "0.1.0.0",
        "01.0.0",
        "0.01.0",
        "0.1.00",
        "0.1.0-alpha",
        "0.1.0+build",
        "v0.1.0",
        "+1.0.0",
        "-1.0.0",
        " 0.1.0",
        "0.1.0 ",
        "0..1",
        "0.1.",
        "1.٣.0",
        &overflow,
    ] {
        assert_eq!(
            raw.parse::<ReleaseVersion>(),
            Err(MalformedReleaseVersion),
            "{raw:?}"
        );
    }
}

#[test]
fn ordering_is_numeric_not_lexical() {
    let parse = |raw: &str| raw.parse::<ReleaseVersion>().unwrap();
    assert!(parse("0.10.0") > parse("0.9.0"));
    assert!(parse("1.0.0") > parse("0.99.99"));
    assert!(parse("0.1.1") > parse("0.1.0"));
    assert_eq!(parse("0.1.0"), ReleaseVersion::new(0, 1, 0));
}
