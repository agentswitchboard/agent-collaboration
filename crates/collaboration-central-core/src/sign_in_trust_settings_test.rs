use super::SignInTrustSettings;

#[test]
fn machine_audience_preserves_the_deployments_exact_d08_address() {
    let mut settings = SignInTrustSettings {
        issuer: "https://signin.example.invalid".into(),
        audience: "identity".into(),
        admin_audience: "admin".into(),
        web_link_audience: "web".into(),
        cli_link_audience: "cli".into(),
        allowed_web_origin: "https://signin.example.invalid".into(),
        machine_audience: String::new(),
        public_origin: "https://central.example.invalid".into(),
        jwks_url: "https://signin.example.invalid/api/auth/jwks".into(),
        service_id: None,
    };
    for address in [
        "https://central.example.invalid/machine",
        "https://central.example.invalid:443/a%2fb",
        "http://localhost:8787/machine",
        "http://127.0.0.1/",
        "http://[::1]:8787/machine",
    ] {
        settings.machine_audience = address.into();
        assert!(settings.machine_audience_is_valid(), "{address}");
        assert_eq!(settings.machine_audience, address);
    }
    for address in [
        "",
        "http://central.example.invalid/machine",
        "https://USER@central.example.invalid/",
        "https://UPPER.invalid/",
        "https://central.invalid/?query=x",
        "https://central.invalid/#fragment",
        "https://central.invalid/a%2",
        "https://central.invalid:0/machine",
        "https://central.invalid:65536/",
        "https://central.invalid:0443/",
    ] {
        settings.machine_audience = address.into();
        assert!(!settings.machine_audience_is_valid(), "{address}");
    }
}

fn link_settings() -> SignInTrustSettings {
    SignInTrustSettings {
        issuer: "https://signin.example.invalid".into(),
        audience: "identity".into(),
        admin_audience: "admin".into(),
        web_link_audience: "web".into(),
        cli_link_audience: "cli".into(),
        allowed_web_origin: "https://signin.example.invalid".into(),
        machine_audience: "https://central.example.invalid/machine".into(),
        public_origin: "https://central.example.invalid".into(),
        jwks_url: "https://signin.example.invalid/api/auth/jwks".into(),
        service_id: None,
    }
}

#[test]
fn every_pair_of_the_five_audiences_must_differ() {
    assert!(link_settings().link_trust_is_valid());
    let fields: [fn(&mut SignInTrustSettings) -> &mut String; 5] = [
        |settings| &mut settings.audience,
        |settings| &mut settings.admin_audience,
        |settings| &mut settings.machine_audience,
        |settings| &mut settings.web_link_audience,
        |settings| &mut settings.cli_link_audience,
    ];
    for (index, first) in fields.iter().enumerate() {
        for audience in ["switchboard-mcp-portal", "switchboard-mcp-connect"] {
            let mut reserved = link_settings();
            *first(&mut reserved) = audience.into();
            assert!(!reserved.audiences_are_distinct());
            assert!(!reserved.link_trust_is_valid());
        }
        for second in fields.iter().skip(index + 1) {
            let mut settings = link_settings();
            let shared = first(&mut settings).clone();
            *second(&mut settings) = shared;
            assert!(!settings.audiences_are_distinct());
            assert!(!settings.link_trust_is_valid());
        }
        let mut empty = link_settings();
        first(&mut empty).clear();
        assert!(!empty.audiences_are_distinct());
    }
}

#[test]
fn the_allowed_web_origin_is_canonical_and_never_central_itself_by_default() {
    for origin in [
        "",
        "null",
        "https://signin.example.invalid/",
        "https://SIGNIN.example.invalid",
        "https://signin.example.invalid:443",
    ] {
        let mut settings = link_settings();
        settings.allowed_web_origin = origin.into();
        assert!(!settings.link_trust_is_valid(), "{origin}");
    }
}

#[test]
fn link_trust_accepts_only_bounded_unique_canonical_origin_lists() {
    let origins = [
        "https://auth.example.invalid",
        "https://app.example.invalid",
        "https://third.example.invalid",
        "https://fourth.example.invalid",
        "https://fifth.example.invalid",
    ];
    let mut settings = link_settings();
    for count in 1..=4 {
        settings.allowed_web_origin = origins[..count].join(",");
        assert!(settings.link_trust_is_valid());
        assert_eq!(settings.issuer, "https://signin.example.invalid");
        assert_eq!(
            settings.jwks_url,
            "https://signin.example.invalid/api/auth/jwks"
        );
    }
    for invalid in [
        origins.join(","),
        format!("{},{}", origins[0], origins[0]),
        format!("{},", origins[0]),
        format!("{}, {}", origins[0], origins[1]),
        format!("{},https://*.example.invalid", origins[0]),
    ] {
        settings.allowed_web_origin = invalid;
        assert!(!settings.link_trust_is_valid());
    }
}
