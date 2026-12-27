//! Pure UTF-8 part slicing and link-frame budget proofs for
//! `ReadMcpToolArguments` over fixed-seed generated texts.
use super::test_fixtures::ORG;
use super::tool_approval_decisions::slice_tool_arguments_part;
use central_link_protocol::mcp_control_plane_rpc::{
    MCP_TOOL_ARGUMENTS_PART_MAX_BYTES, McpPersonRefusal, McpPersonReply, McpPersonRpc,
    McpToolArguments,
};
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, FrameDirection, LINK_MAX_EGRESS_TEXT_BYTES,
    LinkFrame, TypedCallResult, encode_text,
};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::workspace_decode_error::corrupt;

/// Fixed PRNG seed (`"T0140_SE"` in ASCII) so every generated-text case is
/// reproducible across runs and platforms.
const GENERATED_TEXT_SEED: u64 = 0x5430_3134_305f_5345;
/// Canonical 36-byte UUIDv7 correlation id for full link-frame budget proofs.
const PROOF_CORRELATION_ID: &str = "019f0000-0000-7000-8000-00000000d901";

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn pick(&mut self, len: usize) -> usize {
        usize::try_from(self.next_u64() % u64::try_from(len).unwrap()).unwrap()
    }
}

fn check_parts_and_frame_budget(stored: &str, label: &str) {
    let org: OrganizationId = ORG.to_owned().try_into().unwrap();
    let correlation: CorrelationId = PROOF_CORRELATION_ID.parse().unwrap();
    let expected_total = u32::try_from(stored.len()).unwrap();
    let mut from_byte = 0_u32;
    let mut joined = String::with_capacity(stored.len());
    let mut parts = 0_usize;

    loop {
        let reply = slice_tool_arguments_part(stored, from_byte)
            .unwrap_or_else(|error| panic!("{label}: slice failed at {from_byte}: {error:?}"));
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id: correlation.clone(),
            result: Box::new(TypedCallResult::Answered {
                reply: McpPersonRpc::reply(Envelope {
                    target: org.clone(),
                    body: Box::new(reply.clone()),
                }),
            }),
        });
        let encoded = encode_text(&frame, FrameDirection::ToRouter).unwrap();
        assert!(
            encoded.len() <= LINK_MAX_EGRESS_TEXT_BYTES,
            "{label}: part {parts} frame {} > {}",
            encoded.len(),
            LINK_MAX_EGRESS_TEXT_BYTES
        );
        let McpPersonReply::ToolArguments {
            arguments:
                McpToolArguments::Part {
                    text,
                    from_byte: got_from,
                    next_byte,
                    total_bytes,
                },
        } = reply
        else {
            panic!("{label}: expected part, got {reply:?}");
        };
        assert_eq!(got_from, from_byte, "{label}");
        assert_eq!(total_bytes, expected_total, "{label}");
        assert!(!text.is_empty(), "{label}: empty part at {from_byte}");
        assert!(
            text.len() <= MCP_TOOL_ARGUMENTS_PART_MAX_BYTES,
            "{label}: part len {} > {}",
            text.len(),
            MCP_TOOL_ARGUMENTS_PART_MAX_BYTES
        );
        joined.push_str(&text);
        parts += 1;
        match next_byte {
            Some(next) => {
                assert!(
                    next > from_byte && next < expected_total,
                    "{label}: invalid next_byte {next} (from={from_byte}, total={expected_total})"
                );
                assert_eq!(
                    usize::try_from(from_byte).unwrap() + text.len(),
                    usize::try_from(next).unwrap(),
                    "{label}: gap between part end and next_byte"
                );
                from_byte = next;
            }
            None => {
                assert_eq!(
                    usize::try_from(from_byte).unwrap() + text.len(),
                    stored.len(),
                    "{label}: final part did not reach end"
                );
                break;
            }
        }
    }
    assert_eq!(joined, stored, "{label}: reassembled text differed");
    assert!(parts >= 1, "{label}");
}

#[test]
fn generated_texts_reassemble_and_every_reply_fits_its_link_frame() {
    let mut rng = SplitMix64(GENERATED_TEXT_SEED);
    let one = MCP_TOOL_ARGUMENTS_PART_MAX_BYTES;
    let two = 2 * one;

    // 1. Only quotes, sizes around 1 and 2 parts.
    for size in [1, one - 1, one, one + 1, two - 1, two, two + 1] {
        let text = "\"".repeat(size);
        check_parts_and_frame_budget(&text, &format!("quotes-{size}"));
    }

    // 2. Only control characters (worst-case 6x JSON escape expansion: \u00XX).
    let controls: Vec<char> = (0x00_u8..=0x1f_u8)
        .filter(|b| !matches!(b, b'\x08' | b'\x0c' | b'\n' | b'\r' | b'\t'))
        .map(char::from)
        .collect();
    for size in [1, one - 1, one, one + 1, two, two + 17] {
        let mut text = String::with_capacity(size);
        for _ in 0..size {
            text.push(controls[rng.pick(controls.len())]);
        }
        check_parts_and_frame_budget(&text, &format!("controls-{size}"));
    }

    // 3. Only 4-byte UTF-8 characters (with 0..3 byte lead offsets so boundary
    //    lands inside a 4-byte character in every possible position).
    let four_byte = ['🚀', '🎉', '🧪', '𝄞', '𐍈'];
    for lead in 0..4 {
        for chars in [1, one / 4, one / 4 + 1, two / 4, two / 4 + 3] {
            let mut text = String::with_capacity(lead + chars * 4);
            for _ in 0..lead {
                text.push('a');
            }
            for _ in 0..chars {
                text.push(four_byte[rng.pick(four_byte.len())]);
            }
            check_parts_and_frame_budget(&text, &format!("emoji-lead{lead}-{chars}"));
        }
    }

    // 4. Long seeded mixed corpus (ASCII, quotes, backslashes, controls, 2/3/4-byte UTF-8).
    let alphabet = [
        'a', '"', '\\', '{', '}', '[', ']', ':', ',', '\x00', '\x01', '\x1f', '\n', 'é', '中',
        '🚀', '🎉',
    ];
    for case in 0..12 {
        let target_bytes = match case {
            0 => one - 3,
            1 => one,
            2 => one + 1,
            3 => two - 2,
            4 => two,
            5 => two + 5,
            _ => 10_000 + rng.pick(two + 40_000),
        };
        let mut text = String::with_capacity(target_bytes + 4);
        while text.len() < target_bytes {
            text.push(alphabet[rng.pick(alphabet.len())]);
        }
        check_parts_and_frame_budget(&text, &format!("mixed-{case}"));
    }
}

#[test]
fn slice_rejects_empty_and_invalid_positions_and_never_emits_empty_part() {
    assert_eq!(
        slice_tool_arguments_part("", 0),
        Err(corrupt("mcp_operations.canonical_invocation_json"))
    );
    let text = "{\"e\":\"🚀\"}";
    let total = u32::try_from(text.len()).unwrap();
    let emoji_offset = u32::try_from(text.find('🚀').unwrap()).unwrap();
    for bad in [
        total,
        total + 1,
        u32::MAX,
        emoji_offset + 1,
        emoji_offset + 2,
        emoji_offset + 3,
    ] {
        assert_eq!(
            slice_tool_arguments_part(text, bad).unwrap(),
            McpPersonReply::Refused {
                reason: McpPersonRefusal::InvalidPosition
            },
            "offset {bad}"
        );
    }
}
