//! One limit for both sides: what Central would store. Over it the skill list is left out.
use super::*;
use crate::publisher_state::{Publisher, Trigger};
use std::io::Write;

/// A snapshot that Central would store in exactly `bytes`, with the key it takes off first.
fn sized(harness: AccountHarnessKind, bytes: usize, f: &Fixture) -> MachineHarnessSnapshotWire {
    let kind = match harness {
        AccountHarnessKind::Codex => "codex",
        AccountHarnessKind::Claude => "claude",
        _ => panic!("two harnesses are enough"),
    };
    let make = |padding: usize| -> MachineHarnessSnapshotWire {
        serde_json::from_value(json!({
            "machineId": ID, "enrollmentId": ID, "routerRunId": ID, "harness": kind,
            "snapshotRevision": "1", "observedAtMs": 100, "handoffKey": null,
            "profiles": [{
                "profileId": ID, "principalSlotId": null, "label": "one", "harness": kind,
                "ownerPersonId": ID, "authMethod": "oauth",
                "extensionDiscoveries": [{
                    "workspaceId": ID, "bundleRevision": 1, "writtenState": "projected",
                    "discoveryStatus": "unchecked", "expectedSkillNames": ["demo"],
                    "discoveredSkillNames": [], "missingSkillNames": ["demo"],
                    "observedAtMs": null, "errorCode": "x".repeat(padding),
                }],
                "adminStatus": "enabled", "healthState": "healthy",
                "principalState": "authenticated", "runtimeState": "ready",
                "creditPolicy": "disallow", "creditsSummary": { "kind": "none" },
                "creditsBlockedByPolicy": false, "weeklyQuotaFloorBps": null, "windows": [],
                "ineligibilityReason": null,
                "load": {
                    "activeSessions": 0, "inFlightReservations": 0, "fiveMinLoadUnits": 0,
                    "runRateBpsPerHour": null, "confidence": "unknown",
                },
            }],
            "exhaustion": {
                "exhaustionEpisodeStateTag": "available", "earliestResetAtMs": null,
                "timeUntilEarliestResetMs": null, "usableCount": 1, "blockedCount": 0,
                "blockedWithCreditsCount": 0, "reasons": [],
            },
        }))
        .expect("snapshot")
    };
    let encoded = |snapshot: &MachineHarnessSnapshotWire| {
        serde_json::to_vec(snapshot).expect("encoded").len()
    };
    let mut snapshot = make(bytes - encoded(&make(0)));
    assert_eq!(encoded(&snapshot), bytes);
    snapshot.handoff_key = Some(MachineHandoffPublicKeyWire {
        enrollment_id: f.registration.target.enrollment_id.clone(),
        kid: f
            .account
            .0
            .identity
            .kid()
            .to_owned()
            .try_into()
            .expect("kid"),
        ml_dsa_65_public_key_b64: f.public.clone().try_into().expect("key"),
    });
    snapshot
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);
impl Write for Log {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| std::io::Error::other("log"))?
            .extend_from_slice(text);
        Ok(text.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Log {
    fn omissions(&self) -> usize {
        let text = self.0.lock().expect("log");
        String::from_utf8_lossy(&text)
            .matches("omitted oversized skill discovery")
            .count()
    }
}

#[tokio::test]
async fn the_skill_list_stays_up_to_centrals_limit_and_is_left_out_one_byte_over_it() {
    use AccountHarnessKind::{Claude, Codex};
    let log = Log::default();
    let writer = log.clone();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .finish(),
    );
    let mut f = Fixture::idle_start().await;
    let mut publisher = Publisher::default();
    for (harness, bytes, kept, omissions) in [
        (Codex, MAX_HARNESS_SNAPSHOT_BYTES, true, 0),
        (Codex, MAX_HARNESS_SNAPSHOT_BYTES + 1, false, 1),
        (Codex, MAX_HARNESS_SNAPSHOT_BYTES, true, 1),
        (Codex, MAX_HARNESS_SNAPSHOT_BYTES + 1, false, 1),
        (Claude, MAX_HARNESS_SNAPSHOT_BYTES + 1, false, 2),
    ] {
        let snapshot = sized(harness, bytes, &f);
        let account = f.account.clone();
        let link = f.registration.clone();
        let sent = f.traffic.snapshots.len();
        let publishing = account.0.publish_sample(
            &link,
            &mut publisher,
            Trigger::Change,
            harness,
            Ok(snapshot.clone()),
        );
        tokio::pin!(publishing);
        let published = loop {
            tokio::select! {
                biased;
                published = &mut publishing => break published,
                () = f.call_waiting() => {
                    f.pump();
                }
            }
        };
        assert_eq!(published, Some(true), "{harness:?} {bytes}");
        assert_eq!(f.traffic.snapshots.len(), sent + 1);
        let received = f.traffic.snapshots.last().expect("sent");
        let mut expected = snapshot;
        if !kept {
            for profile in &mut expected.profiles {
                profile.extension_discoveries.clear();
            }
        }
        assert!(
            received == &expected,
            "{harness:?} {bytes}: another snapshot was sent"
        );
        assert_eq!(log.omissions(), omissions, "{harness:?} {bytes}");
    }
    f.stop().await;
}
