use super::*;
use hegel::generators as gs;

const WEB_ORIGIN: &str = "https://sign-in.example.invalid";
const JWT_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.";

fn request<'a>(
    origin: &'a [&'a str],
    authorization: &'a [&'a str],
    subprotocol: &'a [&'a str],
) -> LinkUpgradeRequest<'a> {
    LinkUpgradeRequest {
        method_is_get: true,
        query: None,
        upgrade: &["websocket"],
        origin,
        authorization,
        dpop: &[],
        subprotocol,
    }
}

#[test]
fn each_route_takes_its_bearer_only_from_its_own_carriage() {
    let carried = ["switchboard.v1, bearer.a.b.c"];
    assert_eq!(
        check_link_upgrade(
            CentralLinkRoute::Web,
            &request(&[WEB_ORIGIN], &[], &carried),
            WEB_ORIGIN
        ),
        Ok("a.b.c")
    );
    assert_eq!(
        check_link_upgrade(
            CentralLinkRoute::Cli,
            &request(&[], &[], &carried),
            WEB_ORIGIN
        ),
        Ok("a.b.c")
    );
    assert_eq!(
        check_link_upgrade(
            CentralLinkRoute::Machine,
            &request(&[], &["Bearer m.n.o"], &[]),
            WEB_ORIGIN
        ),
        Ok("m.n.o")
    );
    // A person route never reads Authorization, and refuses one that is present.
    for route in [CentralLinkRoute::Web, CentralLinkRoute::Cli] {
        let origin: &[&str] = if route == CentralLinkRoute::Web {
            &[WEB_ORIGIN]
        } else {
            &[]
        };
        assert_eq!(
            check_link_upgrade(
                route,
                &request(origin, &["Bearer a.b.c"], &carried),
                WEB_ORIGIN
            ),
            Err(LinkGateRefusal::Credential)
        );
        assert_eq!(
            check_link_upgrade(route, &request(origin, &["Bearer a.b.c"], &[]), WEB_ORIGIN),
            Err(LinkGateRefusal::Credential)
        );
        let mut with_dpop = request(origin, &[], &carried);
        with_dpop.dpop = &["proof"];
        assert_eq!(
            check_link_upgrade(route, &with_dpop, WEB_ORIGIN),
            Err(LinkGateRefusal::Credential)
        );
    }
    // The machine route never reads the subprotocol.
    assert_eq!(
        check_link_upgrade(
            CentralLinkRoute::Machine,
            &request(&[], &[], &carried),
            WEB_ORIGIN
        ),
        Err(LinkGateRefusal::Credential)
    );
}

#[test]
fn the_checks_run_in_order_with_their_statuses() {
    let carried = ["switchboard.v1, bearer.a.b.c"];
    for route in [
        CentralLinkRoute::Web,
        CentralLinkRoute::Cli,
        CentralLinkRoute::Machine,
    ] {
        let mut queried = request(&["https://elsewhere.invalid"], &[], &[]);
        queried.query = Some("token=x");
        queried.method_is_get = false;
        assert_eq!(
            check_link_upgrade(route, &queried, WEB_ORIGIN)
                .map_err(|refusal| refusal.status(route)),
            Err(400)
        );
        queried.query = Some("");
        let not_upgrade = check_link_upgrade(route, &queried, WEB_ORIGIN).unwrap_err();
        assert_eq!(not_upgrade, LinkGateRefusal::NotUpgrade);
        assert_eq!(
            not_upgrade.status(route),
            if route == CentralLinkRoute::Machine {
                426
            } else {
                405
            }
        );
        let mut plain = request(&[], &[], &carried);
        plain.upgrade = &[];
        assert_eq!(
            check_link_upgrade(route, &plain, WEB_ORIGIN),
            Err(LinkGateRefusal::NotUpgrade)
        );
        // Origin is judged before the credential, which is absent here.
        let wrong_origin = request(&["https://elsewhere.invalid"], &[], &[]);
        assert_eq!(
            check_link_upgrade(route, &wrong_origin, WEB_ORIGIN)
                .map_err(|refusal| refusal.status(route)),
            Err(403)
        );
    }
}

#[test]
fn the_web_route_admits_only_the_exact_configured_origin() {
    let carried = ["switchboard.v1, bearer.a.b.c"];
    for origin in [
        "null",
        "https://sign-in.example.invalid/",
        "https://SIGN-IN.example.invalid",
        "https://sign-in.example.invalid:443",
        "http://sign-in.example.invalid",
        "https://central.example.invalid",
        "",
    ] {
        assert_eq!(
            check_link_upgrade(
                CentralLinkRoute::Web,
                &request(&[origin], &[], &carried),
                WEB_ORIGIN
            ),
            Err(LinkGateRefusal::Origin),
            "{origin}"
        );
    }
    for origins in [&[][..], &[WEB_ORIGIN, WEB_ORIGIN][..]] {
        assert_eq!(
            check_link_upgrade(
                CentralLinkRoute::Web,
                &request(origins, &[], &carried),
                WEB_ORIGIN
            ),
            Err(LinkGateRefusal::Origin)
        );
    }
    // A non-canonical configured origin admits nobody, even its own bytes.
    for configured in ["https://sign-in.example.invalid/", "null", ""] {
        assert_eq!(
            check_link_upgrade(
                CentralLinkRoute::Web,
                &request(&[configured], &[], &carried),
                configured
            ),
            Err(LinkGateRefusal::Origin)
        );
    }
    for route in [CentralLinkRoute::Cli, CentralLinkRoute::Machine] {
        for origin in [WEB_ORIGIN, "null", ""] {
            assert_eq!(
                check_link_upgrade(
                    route,
                    &request(&[origin], &["Bearer x"], &carried),
                    WEB_ORIGIN
                ),
                Err(LinkGateRefusal::Origin)
            );
        }
    }
}

#[test]
fn canonical_origins_are_exactly_the_serialized_ones() {
    for accepted in [
        "https://sign-in.example.invalid",
        "https://sign-in.example.invalid:8443",
        "http://localhost:5173",
        "http://127.0.0.1:8787",
        "http://[::1]:8787",
    ] {
        assert!(is_canonical_web_origin(accepted), "{accepted}");
    }
    for refused in [
        "https://*.example.invalid",
        "null",
        "",
        "https://sign-in.example.invalid/",
        "https://Sign-In.example.invalid",
        "https://sign-in.example.invalid:443",
        "http://sign-in.example.invalid",
        "http://localhost:80",
        "https://user@sign-in.example.invalid",
        "https://sign-in.example.invalid/path",
        "https://sign-in.example.invalid?x=1",
        "wss://sign-in.example.invalid",
    ] {
        assert!(!is_canonical_web_origin(refused), "{refused}");
    }
}

#[test]
fn the_web_route_admits_each_listed_origin_and_narrows_immediately() {
    let origins = [
        "https://auth.example.invalid",
        "https://app.example.invalid",
        "https://third.example.invalid",
        "https://fourth.example.invalid",
    ];
    let carried = ["switchboard.v1, bearer.a.b.c"];
    for count in 1..=4 {
        let configured = origins[..count].join(",");
        assert_eq!(
            parse_allowed_web_origins(&configured),
            Some(origins[..count].to_vec())
        );
        for origin in &origins[..count] {
            assert_eq!(
                check_link_upgrade(
                    CentralLinkRoute::Web,
                    &request(&[origin], &[], &carried),
                    &configured,
                ),
                Ok("a.b.c"),
                "{configured}: {origin}"
            );
        }
        for ambiguous in [
            &[][..],
            &[origins[0], origins[0]][..],
            &[origins[0], origins[1]][..],
        ] {
            assert_eq!(
                check_link_upgrade(
                    CentralLinkRoute::Web,
                    &request(ambiguous, &[], &carried),
                    &configured
                ),
                Err(LinkGateRefusal::Origin)
            );
        }
    }
    let narrowed = origins[1];
    for refused in [
        origins[0],
        "https://app.example.invalid.evil.test",
        "https://evil-app.example.invalid",
        "https://app.example.invali",
    ] {
        assert_eq!(
            check_link_upgrade(
                CentralLinkRoute::Web,
                &request(&[refused], &[], &carried),
                narrowed,
            ),
            Err(LinkGateRefusal::Origin)
        );
    }
    for route in [CentralLinkRoute::Cli, CentralLinkRoute::Machine] {
        for origin in &origins {
            assert_eq!(
                check_link_upgrade(
                    route,
                    &request(&[origin], &["Bearer a.b.c"], &carried),
                    &origins.join(","),
                ),
                Err(LinkGateRefusal::Origin)
            );
        }
    }
}

#[test]
fn malformed_origin_lists_admit_nobody_even_when_an_entry_matches() {
    let origin = "https://app.example.invalid";
    for configured in [
        String::new(),
        format!(",{origin}"),
        format!("{origin},"),
        format!("{origin},,https://auth.example.invalid"),
        format!("{origin}, https://auth.example.invalid"),
        format!("{origin} ,https://auth.example.invalid"),
        format!(" {origin}"),
        format!("{origin},https://*.example.invalid"),
        format!("{origin},https://auth.example.invalid/foo"),
        format!("{origin},https://auth.example.invalid/"),
        format!("{origin},https://AUTH.example.invalid"),
        format!("{origin},https://auth.example.invalid:443"),
        format!("{origin},http://auth.example.invalid"),
        format!("{origin},http://localhost:80"),
        format!("{origin},https://user@auth.example.invalid"),
        format!("{origin},https://auth.example.invalid?x=1"),
        format!("{origin},https://auth.example.invalid#fragment"),
        format!("{origin},null"),
        format!("{origin},{origin}"),
        format!("{origin},https://a.test,https://b.test,https://c.test,https://d.test"),
    ] {
        assert_eq!(parse_allowed_web_origins(&configured), None, "{configured}");
        assert_eq!(
            check_link_upgrade(
                CentralLinkRoute::Web,
                &request(&[origin], &[], &["switchboard.v1, bearer.a.b.c"]),
                &configured,
            ),
            Err(LinkGateRefusal::Origin),
            "{configured}"
        );
    }
}

/// R14: generated canonical sets admit exactly their members. Every draw also
/// exercises duplicate, over-cap, malformed-entry and substring refusals.
#[hegel::test(test_cases = 1000, show_statistics = true)]
fn generated_origin_sets_admit_only_exact_members(case: hegel::TestCase) {
    let count = usize::from(case.draw(gs::integers::<u8>().min_value(1).max_value(4)));
    let suffix = case.draw(gs::integers::<u32>());
    // Indexes make uniqueness structural; host labels vary independently of parsing.
    let origins: Vec<String> = (0..5)
        .map(|index| format!("https://site-{index}-{suffix}.example.invalid"))
        .collect();
    let members: Vec<&str> = origins[..count].iter().map(String::as_str).collect();
    let configured = members.join(",");
    let carried = ["switchboard.v1, bearer.a.b.c"];
    assert_eq!(
        parse_allowed_web_origins(&configured),
        Some(members.clone())
    );
    for member in &members {
        assert_eq!(
            check_link_upgrade(
                CentralLinkRoute::Web,
                &request(&[member], &[], &carried),
                &configured
            ),
            Ok("a.b.c")
        );
        for spoof in [
            format!("{member}.evil.test"),
            member.replacen("https://", "https://evil-", 1),
            member.strip_suffix('d').unwrap().to_owned(),
        ] {
            assert_eq!(
                check_link_upgrade(
                    CentralLinkRoute::Web,
                    &request(&[&spoof], &[], &carried),
                    &configured
                ),
                Err(LinkGateRefusal::Origin)
            );
        }
    }
    case.event(format!(
        "admitted {count} exact members and refused substring spoofs"
    ));
    for (kind, invalid) in [
        ("duplicate", format!("{configured},{}", members[0])),
        ("over-cap", origins.join(",")),
        ("empty", format!("{configured},")),
        (
            "whitespace",
            format!("{configured}, https://other-{suffix}.test"),
        ),
        (
            "wildcard",
            format!("{configured},https://*.example.invalid"),
        ),
        ("path", format!("{configured}/path")),
    ] {
        assert_eq!(parse_allowed_web_origins(&invalid), None);
        assert_eq!(
            check_link_upgrade(
                CentralLinkRoute::Web,
                &request(&[members[0]], &[], &carried),
                &invalid
            ),
            Err(LinkGateRefusal::Origin)
        );
        case.event(format!("refused {kind} list"));
    }
    assert_eq!(
        check_link_upgrade(
            CentralLinkRoute::Web,
            &request(&[&origins[4]], &[], &carried),
            &configured
        ),
        Err(LinkGateRefusal::Origin)
    );
    case.event("refused unlisted origin");
}

#[test]
fn routes_are_read_from_the_exact_path() {
    let organization = "019f0000-0000-7000-8000-00000000f001";
    for (suffix, route) in [
        ("ws/web", CentralLinkRoute::Web),
        ("ws/cli", CentralLinkRoute::Cli),
        ("link", CentralLinkRoute::Machine),
    ] {
        assert_eq!(
            CentralLinkRoute::from_path(&format!("/v1/organizations/{organization}/{suffix}")),
            Some((route, organization))
        );
    }
    for path in [
        format!("/v1/organizations/{organization}/person-link"),
        format!("/v1/organizations/{organization}/ws/web/"),
        format!("/v1/organizations/{organization}/ws"),
        "/v1/organizations//ws/web".to_owned(),
        "/v1/organizations/a/b/ws/cli".to_owned(),
    ] {
        assert_eq!(CentralLinkRoute::from_path(&path), None, "{path}");
    }
}

/// Any JWT text is found in either order, however the client splits the
/// header across values and pads the entries with optional whitespace.
#[hegel::test]
fn a_well_formed_subprotocol_pair_always_yields_its_bearer(case: hegel::TestCase) {
    let length = case.draw(gs::integers::<u8>().min_value(1).max_value(64));
    let letters = gs::sampled_from(JWT_ALPHABET);
    let token: String = (0..length)
        .map(|_| char::from(case.draw(&letters)))
        .collect();
    let bearer = format!("bearer.{token}");
    let padding = gs::sampled_from(vec!["", " ", "\t", "  "]);
    let pad = |entry: &str| format!("{}{entry}{}", case.draw(&padding), case.draw(&padding));
    let (first, second) = if case.draw(gs::booleans()) {
        (pad(LINK_SUBPROTOCOL), pad(&bearer))
    } else {
        (pad(&bearer), pad(LINK_SUBPROTOCOL))
    };
    let joined = format!("{first},{second}");
    let values: Vec<&str> = if case.draw(gs::booleans()) {
        vec![&joined]
    } else {
        vec![&first, &second]
    };
    assert_eq!(parse_link_subprotocols(&values), Some(token.as_str()));
}

/// Adding any third entry, repeating an entry or emptying one is ambiguous.
#[hegel::test]
fn an_ambiguous_subprotocol_list_never_yields_a_bearer(case: hegel::TestCase) {
    let extra = case.draw(gs::sampled_from(vec![
        "",
        LINK_SUBPROTOCOL,
        "bearer.other",
        "switchboard.v2",
        "chat",
    ]));
    let mut entries = vec![LINK_SUBPROTOCOL, "bearer.a.b.c"];
    let at = usize::from(case.draw(gs::integers::<u8>().max_value(2)));
    entries.insert(at, extra);
    let joined = entries.join(",");
    assert_eq!(parse_link_subprotocols(&[&joined]), None);
    let single = case.draw(gs::sampled_from(vec![
        LINK_SUBPROTOCOL,
        "bearer.a.b.c",
        "bearer.",
        "bearer.a b",
        "switchboard.v1 bearer.a",
    ]));
    assert_eq!(parse_link_subprotocols(&[single]), None);
    assert_eq!(
        parse_link_subprotocols(&[LINK_SUBPROTOCOL, "bearer."]),
        None
    );
}
