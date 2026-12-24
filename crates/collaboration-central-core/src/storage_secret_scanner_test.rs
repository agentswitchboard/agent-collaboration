use super::*;

#[test]
fn planted_values_survive_each_encoding_and_embedding_alignment() {
    let secret = b"\xff\xfe\xfb\xff\xef\xfe unique material to plant inside a larger record, more than 32 bytes";
    let check = |value: &[u8], encoding| {
        let hits = scan_bytes_for_arbitrary_secret("fixture", value, secret);
        assert!(
            hits.iter().any(|hit| hit.encoding == encoding),
            "{encoding:?}"
        );
    };
    check(secret, SecretEncodingKind::RawBytes);
    check(
        lowercase_hex(secret).as_bytes(),
        SecretEncodingKind::LowercaseHex,
    );
    for prefix in 0..3 {
        let mut record = vec![0xba; prefix];
        record.extend(secret);
        record.extend([1, 2]);
        check(
            STANDARD.encode(&record).as_bytes(),
            SecretEncodingKind::Base64Standard,
        );
        check(
            URL_SAFE_NO_PAD.encode(&record).as_bytes(),
            SecretEncodingKind::Base64Url,
        );
    }
    for (form, encoding) in [
        (r#"ab\"cd\\ef\n"#, SecretEncodingKind::JsonEscaped),
        ("ab%22cd%5Cef%0A", SecretEncodingKind::UrlEncoded),
        (
            "%61%62%22%63%64%5C%65%66%0A",
            SecretEncodingKind::UrlEncoded,
        ),
    ] {
        assert!(
            scan_bytes_for_arbitrary_secret("log", form.as_bytes(), b"ab\"cd\\ef\n")
                .iter()
                .any(|h| h.encoding == encoding)
        );
    }
    assert!(scan_bytes_for_arbitrary_secret("blank", secret, b"").is_empty());
}

#[test]
fn detects_partial_sqlite_overflow_and_either_ciphertext_without_echoing_it() {
    let kem = (0..1088)
        .map(|n| u8::try_from(n % 251).unwrap())
        .collect::<Vec<_>>();
    let body = vec![0xac; 8000];
    let scan = |bytes: &[u8]| {
        scan_bytes_for_secret_and_ciphertext("db", bytes, b"private material", &kem, &body)
    };
    assert!(scan(&[0; 4096]).is_empty());
    for value in [&kem, &body] {
        let mut pages = vec![0; 4080];
        pages.extend_from_slice(&value[..16]);
        pages.extend_from_slice(&[9; 4]);
        pages.extend_from_slice(&value[16..]);
        for planted in [
            pages,
            value[81..113].to_vec(),
            STANDARD.encode(value).into_bytes(),
        ] {
            let hits = scan(&planted);
            assert!(!hits.is_empty());
            assert!(!format!("{hits:?}").contains("private material"));
        }
    }
}
