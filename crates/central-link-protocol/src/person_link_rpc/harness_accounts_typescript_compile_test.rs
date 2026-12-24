use std::{fs, path::Path};
#[path = "person_link_wire_export_test/compiler.rs"]
mod compiler;

#[test]
fn harness_accounts_typescript_compiles_closed_specimens() {
    let wire = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts/harness-accounts.ts"),
    )
    .unwrap();
    let out = compiler::compile_specimens(
        "harness-accounts-specimens.ts",
        &wire,
        r#"
import type * as Wire from "./central-person-link.js";
const id = "019f0000-0000-7000-8000-00000000d201";
const base = {operationId:id, machineId:id, profileId:id, harness:"grok"} as const;
({ ...base, weeklyQuotaFloorBps:null } satisfies Wire.SetMachineProfilePolicy);
({ ...base, creditPolicy:"allow" } satisfies Wire.SetMachineProfilePolicy);
({ result:"page", snapshots:[], next:null } satisfies Wire.ListMachineHarnessSnapshotsReply);
({ operation:"readStatus", ceremonyId:id } satisfies Wire.MachineOnboardingOp);
({ operation:"readBundle", workspaceId:id } satisfies Wire.WorkspaceExtensionsOp);
({ kind:"limited", balance:"58395.01" } satisfies Wire.CreditsSummaryWire);
({ kind:"secondFactorRequired", withinSeconds:900 } satisfies Wire.MachineOnboardingRefusal);
(["oauth","setupToken","apiKey"] satisfies Wire.HarnessAuthMethodWire[]);
({workspaceId:id,bundleRevision:1,writtenState:"projected",discoveryStatus:"matched",
  expectedSkillNames:["demo"],discoveredSkillNames:["demo"],missingSkillNames:[],
  observedAtMs:100,errorCode:null} satisfies Wire.ProfileExtensionDiscoveryWire);
// @ts-expect-error unknown auth method
("password" satisfies Wire.HarnessAuthMethodWire);
const envelope = {ceremonyId:id,algorithm:"ML-KEM-768+ML-DSA-65+HKDF-SHA512+AES-256-GCM-v2",kemCiphertextB64:"",nonceB64:"",aeadCiphertextB64:""} as const;
(envelope satisfies Wire.SealedHandoffEnvelopeWire);
// @ts-expect-error plaintext is never part of the envelope
({ ...envelope, secret:"plaintext" } satisfies Wire.SealedHandoffEnvelopeWire);
// @ts-expect-error older algorithms are not admitted
({ ...envelope, algorithm:"v1" } satisfies Wire.SealedHandoffEnvelopeWire);
// @ts-expect-error unknown harness
("grokBuild" satisfies Wire.HarnessAccountKindWire);
// @ts-expect-error a skill has no process arguments
({ name:"guide", relativeFiles:[], args:[] } satisfies Wire.WorkspaceSkillEntryWire);
"#,
    );
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
