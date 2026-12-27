use super::*;
use crate::{
    CentralLinkRpc, DataFrame, FrameDirection, LinkFrame, TypedCallResult, decode_text,
    encode_central_egress,
};
use fleet_rpc::Envelope;

fn choices(count: usize) -> Vec<MachineWorkspace> {
    (0..count)
        .map(|index| MachineWorkspace {
            workspace_id: format!("019ac19f-aa00-7000-8000-{index:012x}")
                .parse()
                .unwrap(),
            name: "\u{0001}".repeat(256).try_into().unwrap(),
        })
        .collect()
}

#[test]
fn full_machine_reply_fits_with_framing_and_round_trips_all_ids() {
    for count in [0, 1, 256, 257, 512] {
        let reply = ReadMachineWorkspacesRpc::reply(Envelope {
            target: "019ac19f-aa00-7000-8000-00000000a100"
                .to_owned()
                .try_into()
                .unwrap(),
            body: MachineWorkspacesReply::Answered {
                workspaces: choices(count),
            },
        });
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: "019ac19f-aa00-7000-8000-00000000a123".parse().unwrap(),
            result: Box::new(TypedCallResult::Answered { reply }),
        });
        let (encoded, oversized) = encode_central_egress(
            &frame,
            crate::EgressReader::Mac(crate::MacVocabulary::CURRENT),
        )
        .unwrap()
        .into_parts();
        assert_eq!(oversized, None);
        assert!(encoded.len() <= 1_048_562);
        println!("{count} machine choices in {} bytes", encoded.len());
        assert_eq!(
            decode_text(&encoded, FrameDirection::ToRouter).unwrap(),
            frame
        );
    }
}

#[test]
fn machine_read_cannot_override_the_target_or_supply_bad_choices() {
    for body in [r#"{"machineId":"override"}"#, "[]", r#"{"cursor":1}"#] {
        assert!(serde_json::from_str::<ReadMachineWorkspaces>(body).is_err());
    }
    let mut unordered = choices(2);
    unordered.reverse();
    for workspaces in [unordered, [choices(1), choices(1)].concat(), choices(513)] {
        let wire = serde_json::to_vec(&MachineWorkspacesReply::Answered { workspaces }).unwrap();
        assert!(serde_json::from_slice::<MachineWorkspacesReply>(&wire).is_err());
    }
}

#[test]
fn hegel_d136_directory_accepts_only_complete_strictly_ordered_ids() {
    use hegel::generators as gs;
    let mut reached = [false; 4];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let n = case.draw(gs::integers::<u16>().min_value(2).max_value(512));
        let scenario = case.draw(gs::integers::<u8>().max_value(3));
        let mut items = choices(usize::from(n));
        let position = usize::from(case.draw(gs::integers::<u16>().max_value(n - 2)));
        match scenario {
            0 => {}
            1 => items.swap(position, position + 1),
            2 => items.insert(position, items[position].clone()),
            3 => items = choices(513),
            _ => panic!("case exceeds generator bounds"),
        }
        reached[usize::from(scenario)] = true;
        let wire = serde_json::to_vec(&MachineWorkspacesReply::Answered {
            workspaces: items.clone(),
        })
        .unwrap();
        let decoded = serde_json::from_slice::<MachineWorkspacesReply>(&wire);
        if scenario == 0 {
            assert_eq!(
                decoded.unwrap(),
                MachineWorkspacesReply::Answered { workspaces: items }
            );
        } else {
            assert!(decoded.is_err());
        }
    })
    .settings(hegel::Settings::new().test_cases(128))
    .run();
    assert_eq!(reached, [true; 4]);
}
