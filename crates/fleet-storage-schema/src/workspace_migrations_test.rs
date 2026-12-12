use super::{central_migrator, kek_ledger_migrator};

/// A non-test-support build returns `migrations/central` unchanged, so that
/// directory must hold exactly 0001–0034. test-support appends only the probe
/// fixture after it, so no probe migration can ship.
#[test]
fn production_history_matches_the_approved_catalog_and_test_support_appends_the_probe() {
    let production = sqlx::migrate!("migrations/central")
        .iter()
        .map(|migration| (migration.version, migration.description.to_string()))
        .collect::<Vec<_>>();
    assert_eq!(
        production
            .iter()
            .map(|(version, _)| *version)
            .collect::<Vec<_>>(),
        (1..=34).collect::<Vec<_>>(),
        "{production:?}"
    );
    assert_eq!(production[0].1, "workspace requests");
    assert_eq!(production[1].1, "mail notices timers");
    assert_eq!(production[2].1, "signin authority");
    assert_eq!(production[3].1, "central work attempts");

    assert_eq!(production[4].1, "engine due views");
    assert_eq!(production[5].1, "signin provisioned for engine");

    assert_eq!(production[6].1, "direct message receipts");
    assert_eq!(production[7].1, "machine allowance audit");
    assert_eq!(production[8].1, "engine due entries");
    assert_eq!(production[9].1, "approval requests");
    assert_eq!(production[10].1, "actor identity");
    assert_eq!(production[11].1, "approval applying time");
    assert_eq!(production[12].1, "approval destination request key");
    assert_eq!(production[13].1, "approval destination chain");
    assert_eq!(production[14].1, "approval erasure");
    assert_eq!(production[15].1, "login used client link jtis");
    assert_eq!(production[16].1, "actor machine sessions");
    assert_eq!(production[17].1, "wake delivery and keep warm");
    assert_eq!(production[18].1, "notice window isolation");
    assert_eq!(production[19].1, "s4a wakes");
    assert_eq!(production[20].1, "s4a wake delivery message index");
    assert_eq!(
        production[21].1,
        "workspace collaborations and shared threads"
    );
    assert_eq!(production[22].1, "s4b schedules and runs");
    assert_eq!(production[23].1, "actor switchboard bots");
    assert_eq!(production[24].1, "drop legacy actor identities");
    assert_eq!(production[25].1, "approval provenance and owner decisions");
    assert_eq!(production[26].1, "portable sessions and workspace bots");
    assert_eq!(
        production[27].1,
        "workspace members and durable action approvals"
    );
    assert_eq!(
        production[28].1,
        "keep warm model overrides and session toggles"
    );
    assert_eq!(production[29].1, "session titles");
    assert_eq!(production[30].1, "ticket signing keys and key lifecycle");
    assert_eq!(production[31].1, "workspace auth epoch and revocation log");
    assert_eq!(production[32].1, "mcp control plane");
    assert_eq!(production[33].1, "mcp connect grant redemptions");
    assert!(
        production
            .iter()
            .all(|(_, description)| description != "engine probe fixture")
    );

    let built = central_migrator()
        .iter()
        .map(|migration| (migration.version, migration.description.to_string()))
        .collect::<Vec<_>>();

    #[cfg(feature = "test-support")]
    assert_eq!(
        built,
        production
            .iter()
            .cloned()
            .chain([(35, "engine probe fixture".to_owned())])
            .collect::<Vec<_>>()
    );
    #[cfg(not(feature = "test-support"))]
    assert_eq!(built, production);
}

#[test]
fn kek_ledger_migrator_has_its_independent_schema_history() {
    let ledger = kek_ledger_migrator()
        .iter()
        .map(|migration| (migration.version, migration.description.to_string()))
        .collect::<Vec<_>>();
    assert_eq!(ledger, vec![(1, "kek ledger".to_owned())]);
}
